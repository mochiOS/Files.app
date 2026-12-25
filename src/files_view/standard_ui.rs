//! Files composes standard controls here; filesystem operations stay in FilesView.
use viewkit::theme::component_metrics::browser as ui_size;
use viewkit::theme::SpacingTokens as UiSpacing;
use super::*;
use crate::folder_tree::{TreeAction, TreeMove, TreeTypeAhead, move_focus};
use viewkit::accessibility::{AccessibilityNode, AccessibilityRole};
use viewkit::prelude::{
    ButtonInteractionState, HStack, ListRow, Scroll, ScrollState, SidebarItem as NavigationItem,
    Surface, TextField, TextFieldInteractionState, TextFieldSize, TextTone, Toolbar, VStack,
    ViewExt,
};

pub(super) struct Controls {
    path: TextFieldInteractionState,
    search: TextFieldInteractionState,
    buttons: RefCell<BTreeMap<String, ButtonInteractionState>>,
    pending: Rc<RefCell<Vec<Action>>>,
    content_scroll: ScrollState,
    sidebar_scroll: ScrollState,
    tree_typeahead: TreeTypeAhead,
}

enum Action {
    Target(HitTarget),
    SubmitPath,
    SubmitName,
}

impl Controls {
    pub(super) fn new() -> Self {
        Self {
            path: TextFieldInteractionState::new(),
            search: TextFieldInteractionState::new(),
            buttons: RefCell::new(BTreeMap::new()),
            pending: Rc::new(RefCell::new(Vec::new())),
            content_scroll: ScrollState::new(),
            sidebar_scroll: ScrollState::new(),
            tree_typeahead: TreeTypeAhead::default(),
        }
    }
    fn button(&self, key: impl Into<String>) -> ButtonInteractionState {
        let key = key.into();
        let mut buttons = self.buttons.borrow_mut();
        if buttons.len() >= 1024 && !buttons.contains_key(&key) {
            buttons.clear();
        }
        buttons.entry(key).or_default().clone()
    }
    fn select(&self, target: HitTarget) -> impl FnMut() + 'static {
        let pending = self.pending.clone();
        move || pending.borrow_mut().push(Action::Target(target.clone()))
    }
    fn submit(&self, path: bool) -> impl FnMut() + 'static {
        let pending = self.pending.clone();
        move || {
            pending.borrow_mut().push(if path {
                Action::SubmitPath
            } else {
                Action::SubmitName
            })
        }
    }
}

struct Placed {
    bounds: Rect,
    view: Box<dyn View>,
}
impl Placed {
    fn new(bounds: Rect, view: impl View + 'static) -> Self {
        Self {
            bounds,
            view: Box::new(view),
        }
    }
    fn paint(&self, context: &mut PaintContext<'_>) {
        self.view.paint(self.bounds, context);
    }
}

// Home-relative labels avoid exposing a preview's host storage path while
// leaving filesystem authorization and canonicalization in Browser.
fn location_label(path: &Path, home: &Path) -> String {
    if home != Path::new("/") {
        if let Ok(relative) = path.strip_prefix(home) {
            return if relative.as_os_str().is_empty() {
                "~".into()
            } else {
                format!("~/{}", relative.display())
            };
        }
    }
    path.display().to_string()
}
pub(super) fn location_target(input: &str, home: &Path) -> PathBuf {
    if input == "~" {
        return home.to_path_buf();
    }
    if let Some(relative) = input.strip_prefix("~/") {
        return home.join(relative.trim_start_matches('/'));
    }
    PathBuf::from(input)
}
fn tree_root_title(root: &Path, home: &Path, language: Language) -> &'static str {
    if root == home && root != Path::new("/") {
        language.text("Home", "ホーム")
    } else {
        "/"
    }
}

fn synchronize(state: &FilesState) {
    let path = if state.path_focused {
        state.path_input.clone()
    } else {
        location_label(state.browser.current_dir(), &state.home_directory)
    };
    if state.controls.path.value() != path {
        state.controls.path.set_value(path);
    }
    state.controls.path.set_focused(state.path_focused);
    if state.controls.search.value() != state.browser.search() {
        state.controls.search.set_value(state.browser.search());
    }
    state.controls.search.set_focused(state.search_focused);
    state.controls.content_scroll.set_offset(0., state.scroll);
    state
        .controls
        .sidebar_scroll
        .set_offset(0., state.sidebar_scroll);
}

fn path_field(layout: &Layout, state: &FilesState) -> TextField {
    TextField::with_interaction(state.controls.path.clone())
        .size(layout.metrics.control_size.into())
        .placeholder(state.language.text("Location", "場所"))
        .on_submit(state.controls.submit(true))
}
fn search_field(layout: &Layout, state: &FilesState) -> TextField {
    TextField::with_interaction(state.controls.search.clone())
        .size(layout.metrics.control_size.into())
        .placeholder(state.language.text("Search", "検索"))
        .leading_symbol(IconName::Search)
}
fn name_field(layout: &Layout, state: &FilesState, edit: &NameEdit) -> TextField {
    TextField::with_interaction(edit.input.clone())
        .size(layout.metrics.control_size.into())
        .placeholder(state.language.text("File name", "ファイル名"))
        .on_submit(state.controls.submit(false))
}

fn toolbar_button(
    layout: &Layout,
    state: &FilesState,
    target: HitTarget,
    label: &'static str,
    symbol: IconName,
    enabled: bool,
    selected: bool,
) -> Button {
    Button::with_interaction_and_label(state.controls.button(label), "")
        .leading_symbol(symbol)
        .toolbar()
        .size(layout.metrics.control_size.into())
        .enabled(enabled)
        .style(if selected {
            ButtonStyle::Standard
        } else {
            ButtonStyle::Ghost
        })
        .accessibility_label(label)
        .accessibility_selected(selected)
        .on_click(state.controls.select(target))
}

fn toolbar(layout: &Layout, state: &FilesState) -> Box<dyn View> {
    let side = layout.metrics.control_height;
    let navigation = HStack::new()
        .gap(viewkit::prelude::StackGap::Small)
        .child(
            toolbar_button(
                layout,
                state,
                HitTarget::Back,
                state.language.text("Back", "戻る"),
                IconName::ChevronLeft,
                state.browser.can_go_back(),
                false,
            )
            .frame(side, side)
            .flex_shrink(0.),
        )
        .child(
            toolbar_button(
                layout,
                state,
                HitTarget::Forward,
                state.language.text("Forward", "進む"),
                IconName::ChevronRight,
                state.browser.can_go_forward(),
                false,
            )
            .frame(side, side)
            .flex_shrink(0.),
        )
        .child(
            path_field(layout, state)
                .layout()
                .flex_grow(1.)
                .flex_shrink(1.),
        )
        .child(
            toolbar_button(
                layout,
                state,
                HitTarget::ListMode,
                state.language.text("List view", "リスト表示"),
                IconName::LayoutList,
                true,
                state.browser.view_mode() == ViewMode::List,
            )
            .frame(side, side)
            .flex_shrink(0.),
        )
        .child(
            toolbar_button(
                layout,
                state,
                HitTarget::GridMode,
                state.language.text("Icon view", "アイコン表示"),
                IconName::LayoutGrid,
                true,
                state.browser.view_mode() == ViewMode::Grid,
            )
            .frame(side, side)
            .flex_shrink(0.),
        );
    if layout.stacked_toolbar {
        Box::new(Toolbar::new(
            VStack::new()
                .gap(viewkit::prelude::StackGap::Small)
                .alignment(viewkit::prelude::StackAlignment::Stretch)
                .child(navigation)
                .child(search_field(layout, state)),
        ))
    } else {
        Box::new(Toolbar::new(
            navigation.child(
                search_field(layout, state)
                    .layout()
                    .width(layout.toolbar_field_width)
                    .flex_shrink(1.),
            ),
        ))
    }
}

pub(super) fn paint_toolbar(layout: &Layout, state: &FilesState, context: &mut PaintContext<'_>) {
    synchronize(state);
    toolbar(layout, state).paint(layout.toolbar, context);
}

struct Pane<'a> {
    layout: &'a Layout,
    state: &'a FilesState,
    sidebar: bool,
}
impl View for Pane<'_> {
    fn paint(&self, _: Rect, context: &mut PaintContext<'_>) {
        if self.sidebar {
            paint_sidebar(self.layout, self.state, context);
        } else {
            paint_content(self.layout, self.state, context);
        }
    }
}
pub(super) fn paint_split(layout: &Layout, state: &FilesState, context: &mut PaintContext<'_>) {
    layout.split(
        Pane {
            layout,
            state,
            sidebar: true,
        },
        Pane {
            layout,
            state,
            sidebar: false,
        },
    )
    .paint(layout.body, context);
}

#[derive(Clone)]
enum FileImage {
    Raster(ImageData),
    Vector(SvgData),
    Missing,
}
impl View for FileImage {
    fn measure(&self, constraints: Constraints, _: &mut MeasureContext<'_>) -> Size {
        constraints.constrain(Size::new(ui_size::ICON, ui_size::ICON))
    }
    fn paint(&self, bounds: Rect, context: &mut PaintContext<'_>) {
        match self {
            Self::Raster(image) => Image::new(image.clone())
                .content_mode(ImageContentMode::Fit)
                .paint(bounds, context),
            Self::Vector(svg) => Svg::new(svg.clone()).paint(bounds, context),
            Self::Missing => Icon::new(IconName::File).paint(bounds, context),
        }
    }
}
fn file_image(state: &FilesState, entry: &FileEntry) -> FileImage {
    state
        .icons
        .document(entry)
        .map(FileImage::Raster)
        .or_else(|| state.icons.entry(entry).cloned().map(FileImage::Vector))
        .unwrap_or(FileImage::Missing)
}
fn sidebar_image(state: &FilesState, icon: SidebarIcon) -> impl View + 'static {
    HStack::new().child(
        state
            .icons
            .sidebar(icon)
            .cloned()
            .map(FileImage::Vector)
            .unwrap_or(FileImage::Missing)
            .frame(Theme::current().layout.control_icon_size, Theme::current().layout.control_icon_size),
    )
}

fn favorite_rows(layout: &Layout, state: &FilesState) -> Vec<Placed> {
    let mut items = Vec::new();
    for (index, item) in state.sidebar_items.iter().enumerate() {
        let bounds = layout.favorite_rect(index, state.sidebar_scroll);
        if bounds.intersection(layout.sidebar).is_none() {
            continue;
        }
        let selected = if item.path.is_dir() {
            state.browser.current_dir() == item.path
        } else {
            state.browser.selected() == Some(item.path.as_path())
        };
        items.push(Placed::new(
            bounds,
            NavigationItem::with_interaction(
                state
                    .controls
                    .button(format!("favorite:{}", item.path.display())),
                &item.label,
            )
            .leading(sidebar_image(state, item.icon))
            .selected(selected)
            .on_select(state.controls.select(HitTarget::Sidebar(index))),
        ));
    }
    items
}

fn folder_rows(layout: &Layout, state: &FilesState) -> Vec<Placed> {
    let mut items = Vec::new();
    for (index, row) in state.folder_tree.rows().iter().enumerate() {
        let bounds = tree_row_rect(layout, state, index);
        if bounds.intersection(layout.sidebar).is_none() {
            continue;
        }
        let indent = (row.depth as f32 * UiSpacing::DEFAULT.large).min((layout.sidebar_width - ui_size::TREE_MIN_CONTENT).max(0.));
        let title = if row.depth == 0 {
            tree_root_title(&row.path, &state.home_directory, state.language).into()
        } else {
            row.path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        };
        let item = NavigationItem::with_interaction(
            state
                .controls
                .button(format!("tree:{}", row.path.display())),
            &title,
        )
        .leading(sidebar_image(state, SidebarIcon::Folder))
        .indent(indent + layout.disclosure_width())
        .tree_item(row.depth + 1, row.expandable.then_some(row.expanded))
        .selected(state.browser.current_dir() == row.path)
        .on_select(state.controls.select(HitTarget::TreeNavigate(index)));
        let disclosure = row.expandable.then(|| {
            Button::with_interaction_and_label(
                state
                    .controls
                    .button(format!("expand:{}", row.path.display())),
                "",
            )
            .leading_symbol(if row.expanded {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .toolbar()
            .size(layout.metrics.control_size.into())
            .style(ButtonStyle::Ghost)
            .accessibility_label(if row.expanded {
                match state.language {
                    Language::English => format!("Collapse {title}"),
                    Language::Japanese => format!("{title}を折りたたむ"),
                }
            } else {
                match state.language {
                    Language::English => format!("Expand {title}"),
                    Language::Japanese => format!("{title}を展開"),
                }
            })
            .on_click(state.controls.select(HitTarget::TreeExpand(index)))
        });
        items.push(Placed::new(
            bounds,
            TreeItem {
                item,
                disclosure,
                indent,
                disclosure_width: layout.disclosure_width(),
            },
        ));
    }
    items
}

fn sidebar_rows(layout: &Layout, state: &FilesState) -> Vec<Placed> {
    let mut rows = favorite_rows(layout, state);
    rows.extend(folder_rows(layout, state));
    rows
}

struct TreeItem {
    item: NavigationItem,
    disclosure: Option<Button>,
    indent: f32,
    disclosure_width: f32,
}
impl TreeItem {
    fn arrow(&self, bounds: Rect) -> Rect {
        Rect::new(
            bounds.origin.x + self.indent,
            bounds.origin.y,
            self.disclosure_width,
            bounds.size.height,
        )
    }
}
impl View for TreeItem {
    fn paint(&self, bounds: Rect, context: &mut PaintContext<'_>) {
        self.item.paint(bounds, context);
        if let Some(button) = &self.disclosure {
            button.paint(self.arrow(bounds), context);
        }
    }
    fn handle_event(
        &self,
        bounds: Rect,
        event: &ViewEvent,
        context: &mut EventContext<'_>,
    ) -> EventResult {
        if let Some(button) = &self.disclosure {
            let result = button.handle_event(self.arrow(bounds), event, context);
            if result == EventResult::Consumed && !matches!(event, ViewEvent::PointerMoved { .. }) {
                return result;
            }
        }
        self.item.handle_event(bounds, event, context)
    }
}

fn handle_tree_navigation(
    layout: &Layout,
    state: &mut FilesState,
    event: &ViewEvent,
    context: &mut EventContext<'_>,
) -> bool {
    if state.path_focused
        || state.search_focused
        || state.name_edit.is_some()
        || matches!(event, ViewEvent::PointerPressed { .. } | ViewEvent::FocusChanged { focused: false })
    {
        state.controls.tree_typeahead.clear();
        return false;
    }
    // Left, right, Home, and End already arrive as navigation events after KeyPressed.
    let direction = match event {
        ViewEvent::ArrowLeft => Some(TreeMove::Parent),
        ViewEvent::ArrowRight => Some(TreeMove::Child),
        ViewEvent::Home => Some(TreeMove::First),
        ViewEvent::End => Some(TreeMove::Last),
        ViewEvent::KeyPressed {
            key: Key::ArrowUp,
            modifiers,
        } if modifiers.bits() == 0 => Some(TreeMove::Previous),
        ViewEvent::KeyPressed {
            key: Key::ArrowDown,
            modifiers,
        } if modifiers.bits() == 0 => Some(TreeMove::Next),
        ViewEvent::TextInput { .. } => None,
        _ => return false,
    };
    let focused = state
        .controls
        .buttons
        .borrow()
        .iter()
        .find_map(|(id, button)| {
            let path = id.strip_prefix("tree:").or_else(|| id.strip_prefix("expand:"))?;
            button.is_focused().then(|| (path.to_owned(), button.clone()))
        });
    let Some((path, interaction)) = focused else {
        state.controls.tree_typeahead.clear();
        return false;
    };
    let rows = state.folder_tree.rows();
    let Some(index) = rows.iter().position(|row| row.path.to_string_lossy() == path) else {
        return false;
    };
    if tree_row_rect(layout, state, index).intersection(layout.sidebar).is_none() {
        return false;
    }
    let action = match (direction, event) {
        (Some(direction), _) => {
            state.controls.tree_typeahead.clear();
            move_focus(&rows, index, direction)
        }
        (None, ViewEvent::TextInput { text }) => {
            let title = tree_root_title(
                &rows[0].path, &state.home_directory, state.language,
            );
            state.controls.tree_typeahead
                .find(&rows, index, title, text, Instant::now())
                .map(TreeAction::Focus)
        }
        _ => return false,
    };
    let next = match action {
        Some(TreeAction::Focus(next)) => next,
        Some(TreeAction::Toggle(target)) => {
            FilesView::apply_target(state, layout, Some(HitTarget::TreeExpand(target)));
            target
        }
        None => return true,
    };
    interaction.reset();
    let row = tree_row_rect(layout, state, next);
    let top = layout.sidebar.origin.y;
    let bottom = top + layout.sidebar.size.height;
    if row.origin.y < top {
        state.sidebar_scroll -= top - row.origin.y;
    } else if row.origin.y + row.size.height > bottom {
        state.sidebar_scroll += row.origin.y + row.size.height - bottom;
    }
    state.sidebar_scroll = state.sidebar_scroll.clamp(0., maximum_sidebar_scroll(layout, state));
    state.controls.sidebar_scroll.set_offset(0., state.sidebar_scroll);
    let bounds = tree_row_rect(layout, state, next);
    let focus = ViewEvent::KeyboardFocusRequested { bounds: Some(bounds) };
    for row in sidebar_rows(layout, state) {
        row.view.handle_event(row.bounds, &focus, context);
    }
    // Scrolling can move this row or make it visible for the first time.
    // Commit focus against the next accessibility tree, using the row's
    // identity rather than bounds from the previous frame.
    let path = &rows[next].path;
    let identity = state.controls.button(format!("tree:{}", path.display())).identity();
    context.request_keyboard_focus_after_layout(identity);
    true
}

pub(super) fn paint_sidebar(layout: &Layout, state: &FilesState, context: &mut PaintContext<'_>) {
    context.display_list.push(DrawCommand::PushClip {
        rect: layout.sidebar,
    });
    Text::caption(state.language.text("Favorites", "よく使う項目"))
        .tone(TextTone::Secondary)
        .single_line(true)
        .center_visible_ink(true)
        .paint(layout.favorite_heading(state.sidebar_scroll), context);
    VStack::new().child(viewkit::prelude::Divider::new()).paint(
        Rect::new(
            layout.sidebar.origin.x + UiSpacing::DEFAULT.medium,
            tree_start_y(layout, state) - UiSpacing::DEFAULT.medium,
            layout.sidebar_width - UiSpacing::DEFAULT.extra_large,
            1.,
        ),
        context,
    );
    for row in favorite_rows(layout, state) {
        row.paint(context);
    }
    let folders = folder_rows(layout, state);
    let tree_bounds = folders.iter().map(|row| row.bounds).reduce(Rect::union);
    if let Some(bounds) = tree_bounds.and_then(|bounds| bounds.intersection(layout.sidebar)) {
        let mut tree = AccessibilityNode::new(AccessibilityRole::Tree, bounds);
        tree.label = Some(state.language.text("Folders", "フォルダー").into());
        context.record_accessibility(tree);
    }
    for row in folders {
        row.paint(context);
    }
    context.display_list.push(DrawCommand::PopClip);
    scroller(layout, state, true).paint(layout.sidebar, context);
}

fn entry_rect(layout: &Layout, state: &FilesState, index: usize) -> Rect {
    match state.browser.view_mode() {
        ViewMode::List => Rect::new(
            layout.content.origin.x,
            layout.content.origin.y
                + layout.header_height(ViewMode::List)
                + index as f32 * layout.metrics.row_height
                - state.scroll,
            layout.content.size.width,
            layout.metrics.row_height,
        ),
        ViewMode::Grid => {
            let columns = grid_column_count(layout);
            Rect::new(
                layout.content.origin.x
                    + layout.grid.side
                    + (index % columns) as f32 * layout.metrics.grid_cell.width,
                layout.content.origin.y
                    + layout.header_height(ViewMode::Grid)
                    + UiSpacing::DEFAULT.medium
                    + (index / columns) as f32 * layout.metrics.grid_cell.height
                    - state.scroll,
                layout.metrics.grid_cell.width,
                layout.metrics.grid_cell.height,
            )
        }
    }
}
fn name_rect(grid: GridInsets, bounds: Rect, mode: ViewMode, grid_name_height: f32) -> Rect {
    if mode == ViewMode::List {
        let column = list_columns(bounds)[0];
        Rect::new(
            column.origin.x + UiSpacing::DEFAULT.extra_large,
            bounds.origin.y,
            (column.size.width - UiSpacing::DEFAULT.extra_large).max(0.),
            bounds.size.height,
        )
    } else {
        Rect::new(
            bounds.origin.x + grid.label,
            bounds.origin.y + grid.label_top(),
            (bounds.size.width - grid.label * 2.0).max(0.0),
            grid_name_height,
        )
    }
}
struct EntryContent {
    grid: GridInsets,
    grid_name_height: f32,
    entry: FileEntry,
    image: FileImage,
    mode: ViewMode,
    editing: bool,
    selected: bool,
}
impl View for EntryContent {
    fn paint(&self, bounds: Rect, context: &mut PaintContext<'_>) {
        let name = name_rect(self.grid, bounds, self.mode, self.grid_name_height);
        let image = if self.mode == ViewMode::List {
            let col = list_columns(bounds)[0];
            Rect::new(
                col.origin.x,
                bounds.origin.y + (bounds.size.height - ui_size::CAPTION_HEIGHT) * 0.5,
                ui_size::CAPTION_HEIGHT,
                ui_size::CAPTION_HEIGHT,
            )
        } else {
            Rect::new(
                bounds.origin.x + (bounds.size.width - self.grid.artwork) * 0.5,
                bounds.origin.y + self.grid.artwork_top,
                self.grid.artwork,
                self.grid.artwork,
            )
        };
        self.image.paint(image, context);
        if !self.editing {
            Text::styled(
                &self.entry.name,
                if self.mode == ViewMode::List {
                    TextRole::Label
                } else {
                    grid_name_role(context.environment().input_mode)
                },
            )
            .center_visible_ink(true)
            .single_line(true)
            .alignment(if self.mode == ViewMode::List {
                TextAlignment::Start
            } else {
                TextAlignment::Center
            })
            .paint(name, context);
        }
        if self.mode == ViewMode::List {
            let columns = list_columns(bounds);
            for (index, text) in [
                self.entry.modified.clone(),
                self.entry.size_label(),
                self.entry.kind.label().into(),
            ]
            .into_iter()
            .enumerate()
            {
                Text::caption(text)
                    .center_visible_ink(true)
                    .single_line(true)
                    .tone(if self.selected {
                        TextTone::Primary
                    } else {
                        TextTone::Secondary
                    })
                    .alignment(if index == 1 {
                        TextAlignment::End
                    } else {
                        TextAlignment::Start
                    })
                    .paint(columns[index + 1], context);
            }
        }
    }
}

// Match row virtualization: scrolling requests newly visible files, never the
// whole directory. The worker/cache bounds therefore apply at any directory size.
pub(super) fn thumbnail_paths(layout: &Layout, state: &FilesState) -> Vec<PathBuf> {
    let top = layout.content.origin.y + layout.header_height(state.browser.view_mode());
    state
        .browser
        .entries()
        .iter()
        .enumerate()
        .filter(|(index, entry)| {
            let bounds = entry_rect(layout, state, *index);
            !entry.is_directory()
                && bounds.origin.y + bounds.size.height > top
                && bounds.origin.y < layout.status.origin.y
        })
        .take(128)
        .map(|(_, entry)| entry.path.clone())
        .collect()
}

fn content_rows(layout: &Layout, state: &FilesState) -> Vec<Placed> {
    let entries = state.browser.entries();
    let top = layout.content.origin.y + layout.header_height(state.browser.view_mode());
    entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            let bounds = entry_rect(layout, state, index);
            if bounds.origin.y + bounds.size.height <= top
                || bounds.origin.y >= layout.status.origin.y
            {
                return None;
            }
            let selected = state.browser.is_selected(&entry.path);
            Some(Placed::new(
                bounds,
                ListRow::with_interaction(
                    state
                        .controls
                        .button(format!("entry:{}", entry.path.display())),
                    &entry.name,
                )
                .selected(selected)
                .adjacent_rows(
                    state.browser.view_mode() == ViewMode::List && index > 0,
                    state.browser.view_mode() == ViewMode::List && index + 1 < entries.len(),
                )
                .content(EntryContent {
                    grid: layout.grid,
                    grid_name_height: layout.grid_name_height,
                    entry: (*entry).clone(),
                    image: file_image(state, entry),
                    mode: state.browser.view_mode(),
                    editing: state
                        .name_edit
                        .as_ref()
                        .is_some_and(|edit| edit.path == entry.path),
                    selected,
                })
                .on_select(state.controls.select(HitTarget::Entry(index))),
            ))
        })
        .collect()
}
fn rename_field(layout: &Layout, state: &FilesState) -> Option<Placed> {
    let edit = state.name_edit.as_ref()?;
    let index = state
        .browser
        .entries()
        .iter()
        .position(|entry| entry.path == edit.path)?;
    Some(Placed::new(
        name_rect(
            layout.grid,
            entry_rect(layout, state, index),
            state.browser.view_mode(),
            layout.grid_name_height,
        ),
        name_field(layout, state, edit),
    ))
}

pub(super) fn focus_selected(
    layout: &Layout,
    state: &mut FilesState,
    context: &mut EventContext<'_>,
) {
    let index = state
        .browser
        .entries()
        .iter()
        .position(|entry| Some(entry.path.as_path()) == state.browser.selected());
    let Some(index) = index else {
        return;
    };
    let row = entry_rect(layout, state, index);
    let top = layout.content.origin.y + layout.header_height(state.browser.view_mode());
    let bottom = layout.content.origin.y + layout.content.size.height;
    if row.origin.y < top {
        state.scroll -= top - row.origin.y;
    } else if row.origin.y + row.size.height > bottom {
        state.scroll += row.origin.y + row.size.height - bottom;
    }
    state.scroll = state.scroll.clamp(0., maximum_scroll(layout, state));
    state.controls.content_scroll.set_offset(0., state.scroll);
    state.path_focused = false;
    state.search_focused = false;
    let bounds = entry_rect(layout, state, index);
    let focus = ViewEvent::KeyboardFocusRequested {
        bounds: Some(bounds),
    };
    toolbar(layout, state).handle_event(layout.toolbar, &focus, context);
    for row in content_rows(layout, state) {
        row.view.handle_event(row.bounds, &focus, context);
    }
    context.request_keyboard_focus(bounds);
}

pub(super) fn paint_content(layout: &Layout, state: &FilesState, context: &mut PaintContext<'_>) {
    let height = layout.header_height(state.browser.view_mode());
    if state.browser.view_mode() == ViewMode::List {
        let header = Rect::new(
            layout.content.origin.x,
            layout.content.origin.y,
            layout.content.size.width,
            height,
        );
        Surface::sidebar().paint(header, context);
        context.display_list.push(DrawCommand::PushClip { rect: header });
        for (index, (english, japanese)) in [
            ("Name", "名前"), ("Date Modified", "変更日"), ("Size", "サイズ"), ("Kind", "種類"),
        ].into_iter().enumerate() {
            Text::caption(state.language.text(english, japanese))
                .tone(TextTone::Secondary)
                .center_visible_ink(true)
                .single_line(true)
                .paint(list_columns(header)[index], context);
        }
        context.display_list.push(DrawCommand::PopClip);
    } else {
        let title = state
            .browser
            .current_dir()
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        Text::styled(
            if state.browser.current_dir() == state.home_directory {
                state.language.text("Home", "ホーム")
            } else if title.is_empty() {
                state.language.text("Computer", "コンピューター")
            } else {
                &title
            },
            TextRole::TitleSmall,
        )
        .single_line(true)
        .paint(
            Rect::new(
                layout.content.origin.x + layout.grid.side,
                layout.content.origin.y + layout.grid.top,
                (layout.content.size.width - layout.grid.side * 2.).max(0.0),
                layout.grid_title_height,
            ),
            context,
        );
    }
    let viewport = Rect::new(
        layout.content.origin.x,
        layout.content.origin.y + height,
        layout.content.size.width,
        (layout.content.size.height - height).max(0.),
    );
    context
        .display_list
        .push(DrawCommand::PushClip { rect: viewport });
    for row in content_rows(layout, state) {
        row.paint(context);
    }
    if let Some(field) = rename_field(layout, state) {
        field.paint(context);
    }
    if state.browser.entries().is_empty() {
        let message = Text::body(if state.browser.search().is_empty() {
            state.language.text("This folder is empty", "このフォルダーは空です")
        } else {
            state.language.text("No matching files", "一致するファイルがありません")
        })
        .tone(TextTone::Secondary)
        .alignment(TextAlignment::Center);
        let top_inset = context.theme.spacing.extra_large.min(viewport.size.height / 4.0);
        let measured = message.measure(
            Constraints::loose(Size::new(viewport.size.width, viewport.size.height - top_inset)),
            &mut MeasureContext {
                theme: context.theme,
                typography: context.typography,
                text_measurer: context.text_measurer,
            },
        );
        message.paint(
            Rect::new(
                viewport.origin.x,
                viewport.origin.y + top_inset,
                viewport.size.width,
                measured.height,
            ),
            context,
        );
    }
    context.display_list.push(DrawCommand::PopClip);
    scroller(layout, state, false).paint(layout.content, context);
}

// Files virtualizes rows; standard Scroll owns wheel, dragging and scrollbar
// presentation. The extent and offsets are shared with the virtualized layout.
struct Extent(Size);
impl View for Extent {
    fn measure(&self, constraints: Constraints, _: &mut MeasureContext<'_>) -> Size {
        constraints.constrain(self.0)
    }
    fn paint(&self, _: Rect, _: &mut PaintContext<'_>) {}
}
fn scroller(layout: &Layout, state: &FilesState, sidebar: bool) -> Scroll {
    let (bounds, maximum, scroll) = if sidebar {
        (
            layout.sidebar,
            maximum_sidebar_scroll(layout, state),
            state.controls.sidebar_scroll.clone(),
        )
    } else {
        (
            layout.content,
            maximum_scroll(layout, state),
            state.controls.content_scroll.clone(),
        )
    };
    Scroll::new(scroll).content(Extent(Size::new(
        bounds.size.width,
        bounds.size.height + maximum,
    )))
}

pub(super) fn handle(
    files: &FilesView,
    layout: &Layout,
    event: &ViewEvent,
    context: &mut EventContext<'_>,
) -> bool {
    if handle_tree_navigation(layout, &mut files.state.borrow_mut(), event, context) {
        return true;
    }
    let mut consumed = false;
    {
        let state = files.state.borrow();
        synchronize(&state);
        // Commit an edit before rebuilding the collection for another target.
        if !matches!(
            event,
            ViewEvent::KeyPressed {
                key: Key::Escape,
                ..
            }
        ) {
            if let Some(field) = rename_field(layout, &state) {
                let top = layout.content.origin.y
                    + layout.header_height(state.browser.view_mode());
                let outside = event
                    .position()
                    .is_some_and(|point| !layout.content.contains(point) || point.y < top);
                if outside {
                    if matches!(event, ViewEvent::PointerPressed { .. }) {
                        if let Some(edit) = &state.name_edit {
                            edit.input.set_focused(false);
                        }
                    }
                    field
                        .view
                        .handle_event(field.bounds, &ViewEvent::PointerLeft, context);
                } else {
                    consumed |= field.view.handle_event(field.bounds, event, context)
                        == EventResult::Consumed;
                }
            }
            // Route keyboard input to the focused field before unrelated buttons.
            if consumed && event.position().is_none() {
                // The rename field owns this event.
            } else {
                consumed |= toolbar(layout, &state).handle_event(layout.toolbar, event, context)
                    == EventResult::Consumed;
            }
        }
    }
    {
        let mut state = files.state.borrow_mut();
        state.path_focused = state.controls.path.is_focused();
        state.search_focused = state.controls.search.is_focused();
        state.path_input = state.controls.path.value();
        if let Some(edit) = &mut state.name_edit {
            edit.value = edit.input.value();
        }
        let search = state.controls.search.value();
        if search != state.browser.search() {
            state.browser.clear_search();
            state.browser.push_search(&search);
            state.scroll = 0.;
            state.controls.content_scroll.reset();
            context.request_redraw();
        }
    }
    let broadcast = matches!(
        event,
        ViewEvent::PointerMoved { .. } | ViewEvent::PointerLeft | ViewEvent::FocusChanged { .. }
    );
    if !consumed || broadcast {
        let state = files.state.borrow();
        for sidebar in [true, false] {
            let bounds = if sidebar {
                layout.sidebar
            } else {
                layout.content
            };
            consumed |= scroller(layout, &state, sidebar).handle_event(bounds, event, context)
                == EventResult::Consumed;
        }
        if !consumed || broadcast {
            let header = layout.header_height(state.browser.view_mode());
            let body = Rect::new(
                layout.content.origin.x,
                layout.content.origin.y + header,
                layout.content.size.width,
                (layout.content.size.height - header).max(0.),
            );
            for (viewport, controls) in [
                (layout.sidebar, sidebar_rows(layout, &state)),
                (body, content_rows(layout, &state)),
            ] {
                for control in controls {
                    let outside = event
                        .position()
                        .is_some_and(|point| !viewport.contains(point));
                    let routed = if outside {
                        &ViewEvent::PointerLeft
                    } else {
                        event
                    };
                    let result = control.view.handle_event(control.bounds, routed, context);
                    if !outside {
                        consumed |= result == EventResult::Consumed;
                    }
                }
            }
        }
    }
    let mut state = files.state.borrow_mut();
    state.scroll = state.controls.content_scroll.offset_y();
    state.sidebar_scroll = state.controls.sidebar_scroll.offset_y();
    let pending = std::mem::take(&mut *state.controls.pending.borrow_mut());
    for action in pending {
        match action {
            Action::Target(target) => {
                if FilesView::commit_name_edit(&mut state) {
                    if let (
                        HitTarget::Entry(index),
                        ViewEvent::KeyPressed {
                            key: Key::Enter, ..
                        },
                    ) = (&target, event)
                    {
                        let entry = state.browser.entries().get(*index).cloned().cloned();
                        if let Some(entry) = entry {
                            FilesView::open_path(&mut state, &entry);
                        }
                    } else {
                        FilesView::apply_target(&mut state, layout, Some(target));
                    }
                }
            }
            Action::SubmitName => {
                FilesView::commit_name_edit(&mut state);
            }
            Action::SubmitPath => {
                let path = location_target(&state.path_input, &state.home_directory);
                if FilesView::navigate(&mut state, path) {
                    state.path_focused = false;
                }
            }
        }
        consumed = true;
        context.request_redraw();
    }
    consumed
        || matches!(event, ViewEvent::PointerMoved { position } if layout.toolbar.contains(*position))
}

#[cfg(test)]
mod tests {
    #[test]
    fn touch_opens_folder_once_while_pointer_keeps_double_click_behavior() {
        let (root, view) = fixture();
        let mut state = view.state.borrow_mut();
        let index = state
            .browser
            .entries()
            .iter()
            .position(|entry| entry.is_directory())
            .unwrap();
        let directory = state.browser.entries()[index].path.clone();
        assert!(FilesView::activate_entry(&mut state, index, false));
        assert_eq!(state.browser.current_dir(), root.as_path());
        state.last_click = None;
        assert!(FilesView::activate_entry(&mut state, index, true));
        assert_eq!(state.browser.current_dir(), directory);
        drop(state);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn touch_toolbar_and_rows_fit_keyboard_and_share_hit_geometry() {
        let (root, view) = fixture();
        let environment = WindowEnvironment {
            input_mode: InputMode::Touch,
            safe_area: viewkit::edge_insets::EdgeInsets::new(20., 0., 16., 0.),
            keyboard_occlusion: Some(Rect::new(0., 600., 600., 300.)),
        };
        let layout = Layout::with_environment(Rect::new(0., 0., 600., 900.), environment);
        assert!(layout.stacked_toolbar);
        let mut display = viewkit::draw_command::DisplayList::new();
        let mut nodes = Vec::new();
        let mut measurer = viewkit::typography::TextMeasurer::new();
        toolbar(&layout, &view.state.borrow()).paint(
            layout.toolbar,
            &mut PaintContext::new(
                &mut display,
                &Theme::LIGHT,
                &Theme::LIGHT.typography,
                &mut measurer,
            )
            .with_accessibility_nodes(&mut nodes),
        );
        let fields: Vec<_> = nodes
            .iter()
            .filter(|node| node.role == viewkit::accessibility::AccessibilityRole::TextField)
            .collect();
        assert_eq!(fields.len(), 2);
        assert!(fields.iter().all(|field| field.bounds.size.height >= 44.));
        assert!(
            fields
                .iter()
                .any(|field| field.bounds.size.width >= layout.toolbar.size.width * 0.8)
        );
        assert!(layout.status.origin.y + layout.status.size.height <= 600.);
        assert!(layout.favorite_rect(0, 0.).size.height >= 44.);
        let first = entry_rect(&layout, &view.state.borrow(), 0);
        assert!(matches!(
            hit_test(
                &layout,
                Point::new(
                    first.origin.x + first.size.width * 0.5,
                    first.origin.y + first.size.height * 0.5
                ),
                &view.state.borrow()
            ),
            Some(HitTarget::Entry(0))
        ));
        let wide = Layout::with_environment(
            Rect::new(0., 0., 1280., 800.),
            WindowEnvironment {
                input_mode: InputMode::Touch,
                ..Default::default()
            },
        );
        assert!(!wide.stacked_toolbar);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn toolbar_fields_and_actions_share_native_height_and_center() {
        use viewkit::{
            accessibility::AccessibilityRole, draw_command::DisplayList, typography::TextMeasurer,
        };
        let (root, view) = fixture();
        for theme in [Theme::LIGHT, Theme::DARK, Theme::MATERIAL_LIGHT, Theme::MATERIAL_DARK] {
            for width in [640., 920., 1280.] {
                let mut list = DisplayList::new();
                let mut nodes = Vec::new();
                let mut text = TextMeasurer::new();
                let layout = Layout::with_theme(
                    Rect::new(0., 0., width, 640.),
                    WindowEnvironment::default(),
                    &theme,
                );
                let bounds = layout.toolbar;
                toolbar(&layout, &view.state.borrow())
                .paint(
                    bounds,
                    &mut PaintContext::new(&mut list, &theme, &theme.typography, &mut text)
                        .with_accessibility_nodes(&mut nodes),
                );
                let controls: Vec<_> = nodes
                    .iter()
                    .filter(|node| {
                        matches!(
                            node.role,
                            AccessibilityRole::Button | AccessibilityRole::TextField
                        )
                    })
                    .collect();
                assert_eq!(controls.len(), 6);
                for control in controls {
                    assert_eq!(control.bounds.size.height, theme.controls.height);
                    assert_eq!(
                        control.bounds.origin.y + control.bounds.size.height / 2.,
                        bounds.size.height / 2.
                    );
                    assert!(control.bounds.origin.x >= bounds.origin.x);
                    assert!(control.bounds.origin.x + control.bounds.size.width <= width + 0.01);
                }
            }
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn home_relative_location_navigates_through_the_existing_browser() {
        let (root, view) = fixture();
        {
            let mut state = view.state.borrow_mut();
            state.home_directory = root.clone();
            synchronize(&state);
            assert_eq!(state.controls.path.value(), "~");
            state.path_focused = true;
            state.path_input = "~/child".into();
        }
        send(&view, key(Key::Enter));
        assert_eq!(view.current_directory(), root.join("child"));
        assert!(!view.state.borrow().path_focused);
        let state = view.state.borrow();
        synchronize(&state);
        assert_eq!(state.controls.path.value(), "~/child");
        drop(state);
        std::fs::remove_dir_all(root).unwrap();
    }

    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use viewkit::platform::KeyModifiers;

    #[test]
    fn localized_browser_names_controls_without_changing_the_filesystem_paths() {
        let (root, view) = fixture();
        for (language, location, search, downloads) in [
            (Language::English, "Location", "Search", "Downloads"),
            (Language::Japanese, "場所", "検索", "ダウンロード"),
        ] {
            {
                let mut state = view.state.borrow_mut();
                state.language = language;
                state.sidebar_items = sidebar_items(&root, &SidebarBookmarks::default(), language);
                assert_eq!(state.sidebar_items[2].path, root.join("Downloads"));
            }
            for width in [460., 920.] {
                let bounds = Rect::new(0., 0., width, 640.);
                let theme = Theme::current();
                let mut list = viewkit::draw_command::DisplayList::new();
                let mut text = viewkit::typography::TextMeasurer::new();
                let mut nodes = Vec::new();
                view.paint(bounds, &mut PaintContext::new(&mut list, &theme, &theme.typography, &mut text)
                    .with_viewport_bounds(bounds)
                    .with_accessibility_nodes(&mut nodes));
                for label in [location, search, downloads] {
                    let node = nodes.iter().find(|node| {
                        node.focusable && node.label.as_deref() == Some(label)
                    }).unwrap_or_else(|| panic!("Missing control {label} at width {width}"));
                    assert!(node.bounds.size.width > 0. && node.bounds.size.height > 0.);
                    assert!(node.bounds.origin.x + node.bounds.size.width <= width + 1.);
                }
            }
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    fn fixture() -> (PathBuf, FilesView) {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "files-native-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(root.join("child")).unwrap();
        std::fs::write(root.join("note.txt"), "hello").unwrap();
        (
            root.clone(),
            FilesView::new_with_activation(root, Language::English, None, None),
        )
    }
    fn send(view: &FilesView, event: ViewEvent) {
        let theme = Theme::current();
        // The real runtime retains its text measurer across pointer events.
        // Recreating it here scans host fonts between clicks and can exceed
        // the real 500ms double-click interval under parallel test load.
        thread_local! {
            static TEXT: RefCell<viewkit::typography::TextMeasurer> =
                RefCell::new(viewkit::typography::TextMeasurer::new());
        }
        TEXT.with(|text| {
            view.handle_event(
                Rect::new(0., 0., 920., 640.),
                &event,
                &mut EventContext::new(&theme, &theme.typography, &mut text.borrow_mut()),
            );
        });
    }
    fn key(key: Key) -> ViewEvent {
        ViewEvent::KeyPressed {
            key,
            modifiers: KeyModifiers::default(),
        }
    }

    fn click_entry(view: &FilesView, index: usize, bits: u8) {
        let layout = Layout::new(Rect::new(0., 0., 920., 640.));
        let rect = entry_rect(&layout, &view.state.borrow(), index);
        let position = Point::new(rect.origin.x + 30., rect.origin.y + 20.);
        send(
            view,
            ViewEvent::ModifiersChanged {
                modifiers: KeyModifiers::from_bits(bits),
            },
        );
        send(
            view,
            ViewEvent::PointerPressed {
                position,
                button: PointerButton::Primary,
            },
        );
        // Releasing Ctrl before the mouse must retain press-time intent.
        send(
            view,
            ViewEvent::ModifiersChanged {
                modifiers: KeyModifiers::default(),
            },
        );
        send(
            view,
            ViewEvent::PointerReleased {
                position,
                button: PointerButton::Primary,
            },
        );
    }
    #[test]
    fn ctrl_shift_click_and_right_click_keep_the_selected_group() {
        let (root, view) = fixture();
        for name in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(root.join(name), name).unwrap();
        }
        view.state.borrow_mut().browser.reload();
        click_entry(&view, 1, 0);
        click_entry(&view, 3, KeyModifiers::CONTROL);
        assert_eq!(view.state.borrow().browser.selection_count(), 2);
        click_entry(&view, 4, KeyModifiers::SHIFT);
        assert_eq!(view.state.borrow().browser.selection_count(), 2);
        let layout = Layout::new(Rect::new(0., 0., 920., 640.));
        let row = entry_rect(&layout, &view.state.borrow(), 3);
        send(
            &view,
            ViewEvent::PointerPressed {
                position: Point::new(row.origin.x + 30., row.origin.y + 20.),
                button: PointerButton::Secondary,
            },
        );
        assert_eq!(view.state.borrow().browser.selection_count(), 2);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn select_all_and_delete_confirm_the_group_without_early_writes() {
        let (root, view) = fixture();
        send(&view, ViewEvent::SelectAll);
        assert_eq!(view.state.borrow().browser.selection_count(), 2);
        send(&view, ViewEvent::Delete);
        let count = view.state.borrow().pending_delete.as_ref().unwrap().len();
        assert_eq!(count, 2);
        assert!(root.join("child").exists() && root.join("note.txt").exists());
        let request = view.state.borrow().active_context_request.unwrap();
        send(
            &view,
            ViewEvent::ContextMenuResult {
                request_id: request,
                command_id: Some(CONTEXT_COMMAND_CANCEL_DELETE),
            },
        );
        assert!(view.state.borrow().operation.is_none());
        view.state.borrow_mut().path_focused = true;
        view.state.borrow_mut().browser.clear_selection();
        send(&view, ViewEvent::SelectAll);
        assert_eq!(view.state.borrow().browser.selection_count(), 0);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn space_previews_selected_file_and_escape_preserves_browser_selection() {
        let (root, view) = fixture();
        view.state
            .borrow_mut()
            .browser
            .select(root.join("note.txt"));
        send(&view, key(Key::Space));
        assert!(view.quick_look.borrow().is_open());
        send(&view, ViewEvent::Delete);
        assert!(root.join("note.txt").is_file());
        send(&view, key(Key::Escape));
        assert!(!view.quick_look.borrow().is_open());
        assert_eq!(
            view.state.borrow().browser.selected(),
            Some(root.join("note.txt").as_path())
        );
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn space_keeps_text_fields_and_rename_editing_in_the_browser() {
        let (root, view) = fixture();
        {
            let mut state = view.state.borrow_mut();
            state.browser.select(root.join("note.txt"));
            state.path_focused = true;
        }
        send(&view, key(Key::Space));
        assert!(!view.quick_look.borrow().is_open());
        view.state.borrow_mut().path_focused = false;
        FilesView::begin_rename(
            &mut view.state.borrow_mut(),
            root.join("note.txt"),
            "note.txt".into(),
        );
        send(&view, key(Key::Space));
        assert!(!view.quick_look.borrow().is_open());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn history_navigation_replaces_icons_from_the_previous_directory() {
        let (root, view) = fixture();
        let layout = Layout::new(Rect::new(0., 0., 920., 640.));
        {
            let mut state = view.state.borrow_mut();
            assert!(FilesView::navigate(&mut state, root.join("child")));
            for target in [HitTarget::Back, HitTarget::Forward] {
                state.icons.documents.update(|images| {
                    images.insert("sentinel".into(), ImageData::from_rgba8(1, 1, vec![255; 4]).unwrap());
                });
                assert!(FilesView::apply_target(&mut state, &layout, Some(target)));
                assert!(!state.icons.documents.with(|images| images.contains_key("sentinel")));
            }
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn scaled_browser_messages_and_headings_keep_their_full_line() {
        use viewkit::{draw_command::DisplayList, typography::TextMeasurer};

        let (root, view) = fixture();
        let mut state = view.state.borrow_mut();
        state.home_directory = root.clone();
        assert!(FilesView::navigate(&mut state, root.join("child")));
        for (mut theme, language, empty, column) in [
            (Theme::MATERIAL_LIGHT, Language::English, "This folder is empty", "Name"),
            (Theme::MATERIAL_DARK, Language::Japanese, "このフォルダーは空です", "名前"),
        ] {
            state.language = language;
            theme.typography.body.size = 26.0;
            theme.typography.body.line_height = 40.0;
            theme.typography.title_small.size = 26.0;
            theme.typography.title_small.line_height = 40.0;
            theme.typography.caption.size = 22.0;
            theme.typography.caption.line_height = 34.0;
            for width in [430.0, 920.0] {
                let layout = Layout::with_theme(
                    Rect::new(0.0, 0.0, width, 640.0),
                    WindowEnvironment::default(),
                    &theme,
                );
                let mut text = TextMeasurer::new();
                for (mode, heading) in [(ViewMode::List, column), (ViewMode::Grid, "child")] {
                    state.browser.set_view_mode(mode);
                    let mut list = DisplayList::new();
                    paint_content(
                        &layout,
                        &state,
                        &mut PaintContext::new(&mut list, &theme, &theme.typography, &mut text),
                    );
                    let drawn = |label| list.commands().iter().find_map(|command| match command {
                        DrawCommand::DrawText { command } if command.text == label => Some(command),
                        _ => None,
                    }).unwrap();
                    let empty_text = drawn(empty);
                    assert!(
                        empty_text.bounds.size.height >= empty_text.line_height,
                        "the scaled empty-folder message is clipped"
                    );
                    let expected = Text::body(empty).measure(
                        Constraints::loose(Size::new(empty_text.bounds.size.width, f32::INFINITY)),
                        &mut MeasureContext { theme: &theme, typography: &theme.typography, text_measurer: &mut text },
                    );
                    assert!(empty_text.bounds.size.height >= expected.height);
                    assert!(empty_text.bounds.origin.y + empty_text.bounds.size.height
                        <= layout.content.origin.y + layout.content.size.height);

                    let header_text = drawn(heading);
                    assert!(header_text.bounds.size.height >= header_text.line_height);
                    let first = entry_rect(&layout, &state, 0);
assert!(first.origin.y >= layout.content.origin.y + header_text.line_height);
                    if mode == ViewMode::Grid {
                        assert!(header_text.bounds.origin.y + header_text.bounds.size.height <= first.origin.y);
                    }
                }
            }
        }
        drop(state);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn scaled_grid_keeps_common_names_readable_and_aligned_with_hits() {
        use viewkit::{draw_command::DisplayList, typography::TextMeasurer};

        let (root, view) = fixture();
        let mut state = view.state.borrow_mut();
        for name in ["Downloads", "ダウンロード"] {
            std::fs::create_dir(root.join(name)).unwrap();
        }
        state.browser.reload();
        state.browser.set_view_mode(ViewMode::Grid);

        for (theme, language, name) in [
            (Theme::MATERIAL_LIGHT, Language::English, "Downloads"),
            (Theme::MATERIAL_DARK, Language::Japanese, "ダウンロード"),
        ] {
            state.language = language;
            let index = state.browser.entries().iter().position(|entry| entry.name == name).unwrap();
            for input_mode in [InputMode::Pointer, InputMode::Touch] {
                let environment = WindowEnvironment { input_mode, ..WindowEnvironment::default() };
                let mut scaled_theme = theme;
                let scale = 2.0;
                scaled_theme.typography.caption.size *= scale;
                scaled_theme.typography.caption.line_height *= scale;
                scaled_theme.typography.label.size *= scale;
                scaled_theme.typography.label.line_height *= scale;

                for width in [430.0, 920.0] {
                    let bounds = Rect::new(0.0, 0.0, width, 760.0);
                    let normal = Layout::with_theme(bounds, environment, &theme);
                    let layout = Layout::with_sidebar(
                        bounds, environment, &theme, (SidebarResizeState::default(), "Sidebar"), scale,
                    );
                    let cell = entry_rect(&layout, &state, index);
                    let mut text = TextMeasurer::new();
                    let mut display = DisplayList::new();
                    paint_content(
                        &layout,
                        &state,
                        &mut PaintContext::new(
                            &mut display, &scaled_theme, &scaled_theme.typography, &mut text,
                        ).with_environment(environment),
                    );
                    let command = display.commands().iter().find_map(|operation| match operation {
                        DrawCommand::DrawText { command }
                            if command.text == name && cell.intersection(command.bounds).is_some() =>
                                Some(command),
                        _ => None,
                    }).unwrap_or_else(|| panic!("The enlarged grid name {name} was abbreviated"));
                    assert!(command.bounds.size.height >= command.line_height);
                    let visible = cell.intersection(command.bounds).unwrap();
                    assert!((visible.size.width - command.bounds.size.width).abs() < 0.01);
                    assert!((visible.size.height - command.bounds.size.height).abs() < 0.01);
                    assert!(
                        cell.origin.x + cell.size.width
                            <= layout.content.origin.x + layout.content.size.width + 0.01
                    );
                    assert_eq!(
                        hit_test(&layout, Point::new(cell.origin.x + 3.0, cell.origin.y + 3.0), &state),
                        Some(HitTarget::Entry(index)),
                    );
                    assert!(grid_column_count(&layout) <= grid_column_count(&normal));
                }
            }
        }

        drop(state);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn thumbnails_follow_the_visible_grid_after_scrolling() {
        let (root, view) = fixture();
        for index in 0..200 {
            std::fs::write(root.join(format!("image-{index:03}.png")), []).unwrap();
        }
        let layout = Layout::new(Rect::new(0., 0., 920., 640.));
        {
            let mut state = view.state.borrow_mut();
            state.browser.reload();
            assert_eq!(state.browser.view_mode(), ViewMode::Grid);
            let first = thumbnail_paths(&layout, &state);
            assert!(!first.is_empty() && first.len() < 40);
            state.scroll = maximum_scroll(&layout, &state);
            let last = thumbnail_paths(&layout, &state);
            assert!(
                last.iter()
                    .any(|path| path.file_name().unwrap() == "image-199.png")
            );
            assert!(!last.iter().any(|path| first.contains(path)));
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn native_location_field_replaces_selection_and_navigates_on_submit() {
        let (root, view) = fixture();
        {
            let mut state = view.state.borrow_mut();
            state.path_focused = true;
            state.path_input = root.display().to_string();
        }
        send(&view, ViewEvent::SelectAll);
        send(
            &view,
            ViewEvent::TextInput {
                text: root.join("child").display().to_string(),
            },
        );
        assert_eq!(
            view.state.borrow().path_input,
            root.join("child").display().to_string()
        );
        send(&view, key(Key::Enter));
        assert_eq!(view.current_directory(), root.join("child"));
        assert!(!view.state.borrow().path_focused);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn native_rename_replaces_selected_name_and_escape_cancels() {
        let (root, view) = fixture();
        FilesView::begin_rename(
            &mut view.state.borrow_mut(),
            root.join("note.txt"),
            "note.txt".into(),
        );
        send(
            &view,
            ViewEvent::TextInput {
                text: "renamed.txt".into(),
            },
        );
        send(&view, key(Key::Enter));
        assert_eq!(
            std::fs::read_to_string(root.join("renamed.txt")).unwrap(),
            "hello"
        );
        assert!(!root.join("note.txt").exists());
        FilesView::begin_rename(
            &mut view.state.borrow_mut(),
            root.join("renamed.txt"),
            "renamed.txt".into(),
        );
        send(
            &view,
            ViewEvent::TextInput {
                text: "cancelled.txt".into(),
            },
        );
        send(&view, key(Key::Escape));
        assert!(root.join("renamed.txt").exists());
        assert!(!root.join("cancelled.txt").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn native_rows_activate_on_release_and_keep_directory_double_click() {
        let (root, view) = fixture();
        let layout = Layout::new(Rect::new(0., 0., 920., 640.));
        let rect = entry_rect(&layout, &view.state.borrow(), 0);
        let position = Point::new(rect.origin.x + 40., rect.origin.y + 30.);
        send(
            &view,
            ViewEvent::PointerPressed {
                position,
                button: PointerButton::Primary,
            },
        );
        assert_eq!(view.state.borrow().browser.selected(), None);
        send(
            &view,
            ViewEvent::PointerReleased {
                position,
                button: PointerButton::Primary,
            },
        );
        assert_eq!(
            view.state.borrow().browser.selected(),
            Some(root.join("child").as_path())
        );
        assert_eq!(view.current_directory(), root);
        send(
            &view,
            ViewEvent::PointerPressed {
                position,
                button: PointerButton::Primary,
            },
        );
        send(
            &view,
            ViewEvent::PointerReleased {
                position,
                button: PointerButton::Primary,
            },
        );
        assert_eq!(view.current_directory(), root.join("child"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn focused_native_row_opens_with_enter_without_a_double_click() {
        let (root, view) = fixture();
        let layout = Layout::new(Rect::new(0., 0., 920., 640.));
        let bounds = entry_rect(&layout, &view.state.borrow(), 0);
        send(
            &view,
            ViewEvent::KeyboardFocusRequested {
                bounds: Some(bounds),
            },
        );
        send(&view, key(Key::Enter));
        assert_eq!(view.current_directory(), root.join("child"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn visible_folder_rows_expose_a_named_tree_with_selected_and_expanded_items() {
        use viewkit::draw_command::DisplayList;
        use viewkit::typography::TextMeasurer;

        let (root, view) = fixture();
        let mut state = view.state.borrow_mut();
        state.language = Language::Japanese;
        state.home_directory = root.clone();
        state.folder_tree = FolderTree::new(root.clone());
        state.folder_tree.toggle(&root).unwrap();
        state.folder_tree.toggle(&root.join("child")).unwrap();

        for theme in [Theme::MATERIAL_LIGHT, Theme::MATERIAL_DARK] {
            let layout = Layout::with_theme(
                Rect::new(0., 0., 920., 640.), WindowEnvironment::default(), &theme,
            );
            let mut display = DisplayList::new();
            let mut text = TextMeasurer::new();
            let mut nodes = Vec::new();
            paint_sidebar(&layout, &state, &mut PaintContext::new(
                &mut display, &theme, &theme.typography, &mut text,
            ).with_accessibility_nodes(&mut nodes));

            let tree = nodes.iter().position(|node| node.role == AccessibilityRole::Tree).unwrap();
            assert_eq!(nodes[tree].label.as_deref(), Some("フォルダー"));
            let items: Vec<_> = nodes[tree + 1..].iter()
                .filter(|node| node.role == AccessibilityRole::TreeItem).collect();
            assert_eq!(items.len(), 2);
            let home = items[0];
            assert_eq!(home.label.as_deref(), Some("ホーム"));
            assert!(home.selected && home.focusable);
            let home_position = home.tree_item.unwrap();
            assert_eq!((home_position.level, home_position.expanded), (1, Some(true)));
            let child = items[1];
            assert_eq!(child.label.as_deref(), Some("child"));
            assert!(!child.selected);
            assert_eq!((child.tree_item.unwrap().level, child.tree_item.unwrap().expanded), (2, None));
            assert!(items.iter().all(|item| item.bounds.intersection(nodes[tree].bounds).is_some()));
        }

        drop(state);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn folder_tree_typing_moves_focus_until_enter_opens_the_folder() {
        let (root, view) = fixture();
        let japanese = root.join("資料");
        std::fs::create_dir(&japanese).unwrap();
        view.state.borrow_mut().folder_tree = FolderTree::new(root.clone());
        let layout = Layout::new(Rect::new(0., 0., 920., 640.));
        let bounds = tree_row_rect(&layout, &view.state.borrow(), 0);
        send(&view, ViewEvent::KeyboardFocusRequested { bounds: Some(bounds) });
        send(&view, ViewEvent::ArrowRight);

        send(&view, ViewEvent::TextInput { text: "資".into() });
        assert!(view.state.borrow().controls.button(format!("tree:{}", japanese.display())).is_focused());
        assert_eq!(view.current_directory(), root);
        send(&view, key(Key::Enter));
        assert_eq!(view.current_directory(), japanese);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn folder_tree_keeps_navigation_keys_on_the_focused_branch() {
        let (root, view) = fixture();
        let child = root.join("child");
        let sibling = root.join("second");
        std::fs::create_dir(&sibling).unwrap();
        view.state.borrow_mut().folder_tree = FolderTree::new(root.clone());
        let layout = Layout::new(Rect::new(0., 0., 920., 640.));
        let bounds = tree_row_rect(&layout, &view.state.borrow(), 0);
        send(
            &view,
            ViewEvent::KeyboardFocusRequested {
                bounds: Some(bounds),
            },
        );

        send(&view, key(Key::ArrowRight));
        assert_eq!(view.state.borrow().folder_tree.rows().len(), 1);
        send(&view, ViewEvent::ArrowRight);
        assert_eq!(view.state.borrow().folder_tree.rows().len(), 3);
        send(&view, ViewEvent::ArrowRight);
        assert!(
            view.state.borrow().controls.button(format!("tree:{}", child.display())).is_focused()
        );
        send(&view, key(Key::ArrowDown));
        assert!(
            view.state.borrow().controls.button(format!("tree:{}", sibling.display())).is_focused()
        );
        send(&view, ViewEvent::Home);
        send(&view, ViewEvent::ArrowLeft);
        assert_eq!(view.state.borrow().folder_tree.rows().len(), 1);
        send(&view, ViewEvent::ArrowRight);
        send(&view, ViewEvent::End);
        assert_eq!(view.state.borrow().browser.selected(), None);
        assert_eq!(view.current_directory(), root);
        send(&view, key(Key::Enter));
        assert_eq!(view.current_directory(), sibling);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn typeahead_retains_keyboard_focus_after_a_newly_visible_row_is_painted() {
        use viewkit::{draw_command::DisplayList, event::EventDispatcher, platform::PlatformEvent,
            typography::TextMeasurer};

        let (root, view) = fixture();
        for index in 0..28 {
            std::fs::create_dir(root.join(format!("folder-{index:02}"))).unwrap();
        }
        let destination = root.join("zulu");
        std::fs::create_dir(&destination).unwrap();
        {
            let mut state = view.state.borrow_mut();
            state.folder_tree = FolderTree::new(root.clone());
            state.folder_tree.toggle(&root).unwrap();
        }
        let viewport = Rect::new(0., 0., 920., 480.);
        let theme = Theme::current();
        let layout = Layout::with_theme(viewport, WindowEnvironment::default(), &theme);
        let paint = |text: &mut TextMeasurer| {
            let mut display = DisplayList::new();
            let mut nodes = Vec::new();
            view.paint(viewport, &mut PaintContext::new(&mut display, &theme, &theme.typography, text)
                .with_viewport_bounds(viewport).with_accessibility_nodes(&mut nodes));
            nodes
        };
        let mut dispatcher = EventDispatcher::new();
        let mut text = TextMeasurer::new();
        let before = paint(&mut text);
        assert!(!before.iter().any(|node| node.label.as_deref() == Some("zulu")));
        {
            let mut context = EventContext::new(&theme, &theme.typography, &mut text);
            dispatcher.dispatch(&view, viewport, &PlatformEvent::Focused(true), &mut context);
            dispatcher.set_accessibility_nodes(&before);
            let root_row = tree_row_rect(&layout, &view.state.borrow(), 0);
            view.handle_event(viewport, &ViewEvent::KeyboardFocusRequested { bounds: Some(root_row) }, &mut context);
            dispatcher.dispatch(&view, viewport, &PlatformEvent::TextInput { text: "z".into() }, &mut context);
            assert!(context.focus_visible(), "typeahead is keyboard focus navigation");
            assert_eq!(view.current_directory(), root);
        }
        let after = paint(&mut text);
        assert!(after.iter().any(|node| node.role == AccessibilityRole::TreeItem
            && node.label.as_deref() == Some("zulu") && node.focusable));
        dispatcher.set_accessibility_nodes(&after);
        let mut context = EventContext::new(&theme, &theme.typography, &mut text);
        dispatcher.dispatch(&view, viewport, &PlatformEvent::KeyPressed {
            key: Key::Enter, modifiers: KeyModifiers::default(),
        }, &mut context);
        assert_eq!(view.current_directory(), destination);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn arrow_navigation_moves_native_focus_before_enter() {
        let (root, view) = fixture();
        std::fs::create_dir(root.join("child2")).unwrap();
        {
            let mut state = view.state.borrow_mut();
            state.browser.reload();
            state.browser.set_view_mode(ViewMode::List);
            state.browser.select(root.join("child"));
        }
        let layout = Layout::new(Rect::new(0., 0., 920., 640.));
        let bounds = entry_rect(&layout, &view.state.borrow(), 0);
        send(
            &view,
            ViewEvent::KeyboardFocusRequested {
                bounds: Some(bounds),
            },
        );
        send(&view, key(Key::ArrowDown));
        send(&view, key(Key::Enter));
        assert_eq!(view.current_directory(), root.join("child2"));
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod location_presentation_tests {
    use super::*;
    #[test]
    fn home_labels_round_trip_without_confusing_system_root_or_sibling_paths() {
        for home in [
            Path::new("/home/example"),
            Path::new("/preview/session/home"),
        ] {
            for relative in ["", "Documents", "Documents/日本語"] {
                let path = home.join(relative);
                let label = location_label(&path, home);
                assert_eq!(location_target(&label, home), path);
                assert!(!label.contains("/preview/session"));
            }
            assert_eq!(tree_root_title(home, home, Language::English), "Home");
            assert_eq!(tree_root_title(home, home, Language::Japanese), "ホーム");
            assert_eq!(tree_root_title(Path::new("/"), home, Language::Japanese), "/");
        }
        assert_eq!(
            location_label(Path::new("/home/example2"), Path::new("/home/example")),
            "/home/example2"
        );
        assert_eq!(
            location_label(Path::new("/system"), Path::new("/")),
            "/system"
        );
        assert_eq!(
            location_target("~//Documents", Path::new("/home/example")),
            Path::new("/home/example/Documents")
        );
    }
}
