use viewkit::theme::component_metrics::dialog as ui_size;
use viewkit::theme::SpacingTokens as UiSpacing;
mod browser;
mod batch;
mod file_association;
mod file_clipboard;
mod files_view;
mod folder_tree;
mod operations;
mod sidebar;
mod thumbnails;
mod quick_look;
mod default_application;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::OnceLock;
use std::sync::atomic::AtomicBool;

use appcore::localization::Language;
use appcore::prelude::ContentType;
use files_view::FilesView;
use mochios_workspace_protocol as workspace_protocol;
use viewkit::event::{EventContext, EventResult, ViewEvent};
use viewkit::prelude::*;
use viewkit::view::{Constraints, MeasureContext, PaintContext};

struct FilesApp {
    files: FilesView,
}

impl App for FilesApp {
    type Body = FilesView;

    fn new() -> Self {
        Self {
            files: FilesView::new(),
        }
    }

    fn window(&self) -> WindowOptions {
        WindowOptions::new(self.files.language().text("Files", "ファイル"))
            .size_profile(viewkit::app::WindowProfile::Browser)
            .resizable(true)
    }

    fn body(&self, _context: &ViewContext) -> Self::Body {
        self.files.clone()
    }
}

#[derive(Clone)]
struct SystemPanelConfiguration {
    workspace_endpoint: u64,
    token: [u8; workspace_protocol::FILE_PANEL_TOKEN_LEN],
    mode: u16,
    title: String,
    initial_directory: String,
    suggested_name: String,
    allowed_content_types: Vec<ContentType>,
}

static SYSTEM_PANEL: OnceLock<SystemPanelConfiguration> = OnceLock::new();
static SYSTEM_PANEL_COMPLETED: AtomicBool = AtomicBool::new(false);

#[derive(Clone)]
struct SystemPanelBody {
    language: Language,
    files: FilesView,
    name_field: Option<Rc<TextField>>,
    cancel: Rc<Button>,
    accept: Rc<Button>,
    disabled_open: Option<Rc<Button>>,
    overwrite: Rc<RefCell<Option<Rc<dyn View>>>>,
}

struct PanelLayout {
    content: Rect,
    footer: Rect,
    cancel: Rect,
    accept: Rect,
    name: Option<(Rect, Rect)>,
}

impl SystemPanelBody {
    fn new(configuration: SystemPanelConfiguration, language: Language) -> Self {
        let initial_directory = panel_initial_directory(&configuration);
        let overwrite = Rc::new(RefCell::new(None));
        let cancel_configuration = configuration.clone();
        let cancel = Button::new(language.text("Cancel", "キャンセル"))
            .size(ButtonSize::Small)
            .style(ButtonStyle::Standard)
            .on_click(move || {
                let _ = complete_system_panel(&cancel_configuration, 1, Path::new(""));
            });

        if configuration.mode != workspace_protocol::FILE_PANEL_MODE_SAVE {
            let activated_configuration = configuration.clone();
            let allowed_content_types = configuration.allowed_content_types.clone();
            let files = FilesView::new_picker(
                initial_directory,
                language,
                move |path| path_matches_content_types(path, &allowed_content_types),
                move |path| complete_system_panel(&activated_configuration, 0, path),
            );
            let accept_files = files.clone();
            let label = if configuration.mode == workspace_protocol::FILE_PANEL_MODE_EDIT {
                language.text("Open for Editing", "編集用に開く")
            } else {
                language.text("Open", "開く")
            };
            let interaction = ButtonInteractionState::new();
            let open_button = || Button::with_interaction_and_label(interaction.clone(), label)
                .size(ButtonSize::Small)
                .style(ButtonStyle::Accent);
            let disabled_open = open_button().enabled(false);
            let accept = open_button().on_click(move || {
                if accept_files.can_activate_selected() {
                    accept_files.activate_selected();
                }
            });
            Self {
                language,
                files,
                name_field: None,
                cancel: Rc::new(cancel),
                accept: Rc::new(accept),
                disabled_open: Some(Rc::new(disabled_open)),
                overwrite,
            }
        } else {
            let name = TextFieldInteractionState::new();
            name.set_value(configuration.suggested_name.clone());
            name.set_focused(true);

            let activated_name = name.clone();
            let files = FilesView::new_picker(
                initial_directory,
                language,
                |_| true,
                move |path| {
                    if let Some(file_name) = path.file_name().and_then(|value| value.to_str()) {
                        activated_name.set_value(file_name);
                        activated_name.set_focused(true);
                    }
                    Ok(())
                },
            );
            let submit_configuration = configuration.clone();
            let submit_files = files.clone();
            let submit_name = name.clone();
            let submit_overwrite = overwrite.clone();
            let name_field = TextField::with_interaction(name.clone())
                .size(TextFieldSize::Medium)
                .placeholder(language.text("File name", "ファイル名"))
                .on_submit(move || {
                    complete_save_selection(
                        &submit_configuration,
                        &submit_files,
                        &submit_name,
                        &submit_overwrite,
                    );
                });
            let accept_configuration = configuration.clone();
            let accept_files = files.clone();
            let accept_name = name;
            let accept_overwrite = overwrite.clone();
            let accept = Button::new(language.text("Save", "保存"))
                .size(ButtonSize::Small)
                .style(ButtonStyle::Accent)
                .on_click(move || {
                    complete_save_selection(
                        &accept_configuration,
                        &accept_files,
                        &accept_name,
                        &accept_overwrite,
                    );
                });
            Self {
                language,
                files,
                name_field: Some(Rc::new(name_field)),
                cancel: Rc::new(cancel),
                accept: Rc::new(accept),
                disabled_open: None,
                overwrite,
            }
        }
    }

    fn can_accept(&self) -> bool {
        self.disabled_open.is_none() || self.files.can_activate_selected()
    }

    fn accept_button(&self, enabled: bool) -> &Button {
        self.disabled_open.as_deref().filter(|_| !enabled).unwrap_or(&self.accept)
    }

    fn name_label(&self) -> Text {
        Text::label(self.language.text("Save As:", "ファイル名")).single_line(true)
    }

    fn panel_layout(&self, bounds: Rect, context: &mut MeasureContext<'_>) -> PanelLayout {
        let theme = context.theme;
        let padding = theme.spacing.medium.min(bounds.size.width * ui_size::INSET_LIMIT).min(bounds.size.height * ui_size::INSET_LIMIT);
        let width = (bounds.size.width - 2.0 * padding).max(0.0);
        let gap = theme.spacing.small.min(width * ui_size::INSET_LIMIT);
        let unconstrained = Constraints::loose(Size::new(f32::INFINITY, f32::INFINITY));
        let cancel_size = self.cancel.measure(unconstrained, context);
        let accept_size = self.accept.measure(unconstrained, context);
        let cancel_width = cancel_size.width.min((width - gap) / 2.0);
        let accept_width = accept_size.width.min(width - gap - cancel_width);
        let label = self.name_label().measure(unconstrained, context);
        let actions_width = cancel_width + gap + accept_width;
        let name_min = label.width + gap + theme.layout.compact_form_control_width;
        let stacked = self.name_field.is_some() && actions_width + gap + name_min > width;
        let rows = if stacked { 2.0 } else { 1.0 };
        let between_rows = if stacked { gap } else { 0.0 };
        let field_height = self.name_field.as_ref()
            .map_or(0.0, |field| field.measure(unconstrained, context).height);
        let row_height = cancel_size.height.max(accept_size.height).max(label.height).max(field_height)
            .min(((bounds.size.height - 2.0 * padding - between_rows) / rows).max(0.0));
        let footer_height = (2.0 * padding + rows * row_height + between_rows).min(bounds.size.height);
        let content = Rect::new(bounds.origin.x, bounds.origin.y, bounds.size.width, bounds.size.height - footer_height);
        let footer = Rect::new(bounds.origin.x, bounds.origin.y + content.size.height, bounds.size.width, footer_height);
        let left = footer.origin.x + padding;
        let right = footer.origin.x + footer.size.width - padding;
        let button_y = footer.origin.y + padding + (rows - 1.0) * row_height + between_rows;
        let accept = Rect::new(right - accept_width, button_y, accept_width, row_height);
        let cancel = Rect::new(accept.origin.x - gap - cancel_width, button_y, cancel_width, row_height);
        let name = self.name_field.as_ref().map(|_| {
            let name_right = if stacked { right } else { cancel.origin.x - gap };
            let name_width = (name_right - left).max(0.0);
            let label_width = label.width.min((name_width - gap).max(0.0) / 2.0);
            let height = label.height.min(row_height);
            let y = footer.origin.y + padding;
            (
                Rect::new(left, y + (row_height - height) / 2.0, label_width, height),
                Rect::new(left + label_width + gap, y, (name_width - label_width - gap).max(0.0), row_height),
            )
        });
        PanelLayout { content, footer, cancel, accept, name }
    }
}

fn panel_initial_directory(configuration: &SystemPanelConfiguration) -> PathBuf {
    let requested = PathBuf::from(&configuration.initial_directory);
    if requested.is_dir() {
        requested
    } else {
        std::env::var_os("MOCHIOS_PREVIEW_ROOT")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .filter(|path| path.is_dir())
            .unwrap_or_else(|| PathBuf::from("/"))
    }
}

#[derive(Debug, PartialEq, Eq)]
enum SaveDestination {
    New(PathBuf),
    Existing(PathBuf),
}

fn save_destination(
    directory: &Path,
    value: &str,
    allowed: &[ContentType],
    language: Language,
) -> Result<SaveDestination, String> {
    if value.is_empty() || value == "." || value == ".." || value.contains(['/', '\0']) {
        return Err(language.text("Enter a valid file name", "ファイル名を確認してください。").into());
    }
    let destination = directory.join(value);
    if !path_matches_content_types(&destination, allowed) {
        return Err(language.text("This file type is not allowed", "このファイル形式は保存できません。").into());
    }
    match std::fs::symlink_metadata(&destination) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err(language.text("Choose a regular file rather than a symbolic link", "シンボリックリンクではなく通常のファイルを選択してください。").into())
        }
        Ok(metadata) if !metadata.is_file() => {
            Err(language.text("A folder or special file already uses this name", "同じ名前のフォルダーまたは特殊ファイルが存在します。").into())
        }
        Ok(_) => Ok(SaveDestination::Existing(destination)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(SaveDestination::New(destination))
        }
        Err(error) => Err(format!("{} {error}", language.text("Cannot inspect the destination.", "保存先を確認できませんでした。"))),
    }
}

fn complete_save_selection(
    configuration: &SystemPanelConfiguration,
    files: &FilesView,
    name: &TextFieldInteractionState,
    overwrite: &Rc<RefCell<Option<Rc<dyn View>>>>,
) {
    if overwrite.borrow().is_some() {
        return;
    }
    let language = files.language();
    match save_destination(
        &files.current_directory(),
        &name.value(),
        &configuration.allowed_content_types,
        language,
    ) {
        Err(error) => {
            files.report_error(error);
            name.set_focused(true);
        }
        Ok(SaveDestination::New(destination)) => {
            if let Err(error) = complete_system_panel(configuration, 0, &destination) {
                files.report_error(error);
            }
        }
        Ok(SaveDestination::Existing(destination)) => {
            // Weak references keep the dialog and its callbacks from retaining one another.
            let cancel = Rc::downgrade(overwrite);
            let dismiss = cancel.clone();
            let replace = cancel.clone();
            let configuration = configuration.clone();
            let files = files.clone();
            let file_name = destination.file_name().unwrap_or_default().to_string_lossy();
            let title = match language {
                Language::English => format!("Replace “{file_name}”?"),
                Language::Japanese => format!("「{file_name}」を置き換えますか？"),
            };
            let cancel_button =
                Button::new(language.text("Cancel", "キャンセル"))
                    .style(ButtonStyle::Standard)
                    .on_click(move || {
                        if let Some(prompt) = cancel.upgrade() {
                            prompt.borrow_mut().take();
                        }
                    });
            let replace_button =
                Button::new(language.text("Replace", "置き換える"))
                    .style(ButtonStyle::Primary)
                    .on_click(move || {
                        if let Some(prompt) = replace.upgrade() {
                            prompt.borrow_mut().take();
                        }
                        // Recheck type after confirmation before passing the path to the writer.
                        let file_name = destination
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or_default();
                        match save_destination(
                            destination.parent().unwrap(),
                            file_name,
                            &configuration.allowed_content_types,
                            language,
                        ) {
                            Ok(_) => {
                                if let Err(error) =
                                    complete_system_panel(&configuration, 0, &destination)
                                {
                                    files.report_error(error);
                                }
                            }
                            Err(error) => files.report_error(error),
                        }
                    });
            let message = VStack::new()
                .gap(StackGap::Medium)
                .alignment(StackAlignment::Stretch)
                .child(Text::styled(title.clone(), TextRole::TitleSmall))
                .child(Text::body(language.text(
                    "A file with this name already exists. Replacing it will overwrite its contents.",
                    "同じ名前のファイルがあります。置き換えると、現在の内容が上書きされます。",
                )));
            let content = VStack::new()
                .gap(StackGap::Medium)
                .alignment(StackAlignment::Stretch)
                .child(Scroll::vertical(message)
                    .reserve_vertical_scrollbar_space()
                    .layout()
                    .flex_grow(1.0))
                .child(HStack::new()
                    .gap(StackGap::Small)
                    .distribution(StackDistribution::End)
                    .child(cancel_button)
                    .child(replace_button)
                    .layout()
                    .flex_shrink(0.0));
            let dialog = Dialog::new()
                .accessibility_label(title)
                .on_dismiss(move || {
                    if let Some(prompt) = dismiss.upgrade() {
                        prompt.borrow_mut().take();
                    }
                })
                .content(content);
            *overwrite.borrow_mut() = Some(Rc::new(dialog));
        }
    }
}

fn overwrite_bounds(bounds: Rect, theme: &Theme) -> Rect {
    let width = theme
        .layout
        .dialog_width
        .min((bounds.size.width - UiSpacing::DEFAULT.double_extra_large).max(0.0));
    let height = theme
        .layout
        .dialog_height
        .max(ui_size::MIN_HEIGHT)
        .min((bounds.size.height - UiSpacing::DEFAULT.double_extra_large).max(0.0));
    Rect::new(
        bounds.origin.x + (bounds.size.width - width) / 2.0,
        bounds.origin.y + (bounds.size.height - height) / 2.0,
        width,
        height,
    )
}

fn path_matches_content_types(path: &Path, allowed: &[ContentType]) -> bool {
    allowed.is_empty()
        || allowed
            .iter()
            .any(|content_type| ContentType::for_path(path).conforms_to(content_type))
}

impl View for SystemPanelBody {
    fn measure(&self, constraints: Constraints, _context: &mut MeasureContext<'_>) -> Size {
        constraints.constrain(constraints.maximum)
    }

    fn paint(&self, bounds: Rect, context: &mut PaintContext<'_>) {
        let layout = self.panel_layout(bounds, &mut MeasureContext {
            theme: context.theme,
            typography: context.typography,
            text_measurer: context.text_measurer,
        });
        self.files.paint(layout.content, context);
        Surface::pane().paint(layout.footer, context);
        if let (Some(field), Some((label, value))) = (self.name_field.as_ref(), layout.name) {
            self.name_label().paint(label, context);
            field.paint(value, context);
        }
        self.cancel.paint(layout.cancel, context);
        self.accept_button(self.can_accept()).paint(layout.accept, context);
        if let Some(prompt) = self.overwrite.borrow().as_ref() {
            prompt.paint(overwrite_bounds(bounds, context.theme), context);
        }
    }

    fn handle_event(
        &self,
        bounds: Rect,
        event: &ViewEvent,
        context: &mut EventContext<'_>,
    ) -> EventResult {
        let prompt = self.overwrite.borrow().clone();
        if let Some(prompt) = prompt {
            let result = prompt.handle_event(overwrite_bounds(bounds, context.theme()), event, context);
            if self.overwrite.borrow().is_none() {
                context.request_redraw();
            }
            // Tab is routed to the foremost focus scope by EventDispatcher.
            if matches!(event, ViewEvent::KeyPressed { key: Key::Tab, .. }) {
                return result;
            }
            return EventResult::Consumed;
        }
        let layout = self.panel_layout(bounds, &mut context.measure_context());
        let was_enabled = self.can_accept();
        let mut result = self.cancel.handle_event(layout.cancel, event, context)
            .merge(self.accept_button(was_enabled).handle_event(layout.accept, event, context));
        if let (Some(field), Some((_, value))) = (self.name_field.as_ref(), layout.name) {
            result = result.merge(field.handle_event(value, event, context));
        }
        if !result.is_consumed() {
            result = result.merge(self.files.handle_event(layout.content, event, context));
        }
        if self.overwrite.borrow().is_some() {
            context.request_redraw();
        } else if self.can_accept() != was_enabled {
            context.request_redraw_in(layout.footer);
        }
        result
    }
}

struct SystemPanelApp {
    body: SystemPanelBody,
}

impl App for SystemPanelApp {
    type Body = SystemPanelBody;

    fn new() -> Self {
        Self {
            body: SystemPanelBody::new(
                SYSTEM_PANEL
                    .get()
                    .expect("system panel configuration")
                    .clone(),
                Language::current(),
            ),
        }
    }

    fn window(&self) -> WindowOptions {
        let configuration = SYSTEM_PANEL.get().expect("system panel configuration");
        WindowOptions::new(&configuration.title)
            .size_profile(viewkit::app::WindowProfile::Browser)
            .resizable(true)
    }

    fn body(&self, _context: &ViewContext) -> Self::Body {
        self.body.clone()
    }

    fn close_requested(&mut self) -> bool {
        if let Some(configuration) = SYSTEM_PANEL.get() {
            let _ = complete_system_panel(configuration, 1, Path::new(""));
        }
        true
    }
}

fn complete_system_panel(
    configuration: &SystemPanelConfiguration,
    status: i32,
    path: &Path,
) -> Result<(), String> {
    #[cfg(target_os = "mochios")]
    {
        let path = path
            .to_str()
            .ok_or_else(|| String::from("The path is not valid UTF-8."))?;
        let result = workspace_protocol::FilePanelResult {
            status,
            token: configuration.token,
            path,
        };
        let mut payload = vec![0u8; workspace_protocol::FILE_PANEL_RESULT_PREFIX_LEN + path.len()];
        let payload_length = workspace_protocol::encode_file_panel_result(result, &mut payload)
            .map_err(|_| String::from("The selection could not be encoded."))?;
        let mut request = vec![0u8; workspace_protocol::HEADER_LEN + payload_length];
        let request_length = workspace_protocol::encode(
            workspace_protocol::OP_FILE_PANEL_COMPLETE,
            1,
            0,
            &payload[..payload_length],
            &mut request,
        )
        .map_err(|_| String::from("The selection could not be encoded."))?;
        if SYSTEM_PANEL_COMPLETED.swap(true, std::sync::atomic::Ordering::AcqRel) {
            return Ok(());
        }
        let mut reply = vec![0u8; workspace_protocol::MAX_MESSAGE_LEN];
        let message = match mochi_user_platform::ipc::call(
            configuration.workspace_endpoint,
            &request[..request_length],
            &mut reply,
        ) {
            Ok(message) => message,
            Err(_) => {
                SYSTEM_PANEL_COMPLETED.store(false, std::sync::atomic::Ordering::Release);
                return Err(String::from("The workspace did not accept the selection."));
            }
        };
        let reply_length = (message & 0xffff_ffff) as usize;
        let response = reply
            .get(..reply_length)
            .and_then(|bytes| workspace_protocol::decode(bytes).ok());
        if let Some(message) = response {
            if message.opcode == workspace_protocol::OP_FILE_PANEL_OPERATION_ERROR {
                SYSTEM_PANEL_COMPLETED.store(false, std::sync::atomic::Ordering::Release);
                let error = workspace_protocol::decode_file_panel_finish(message.payload)
                    .ok()
                    .filter(|finish| finish.status == 1 && finish.token == configuration.token)
                    .map(|finish| finish.error.to_owned())
                    .filter(|error| !error.is_empty())
                    .unwrap_or_else(|| String::from("The application could not use this file."));
                return Err(error);
            }
        }
        let accepted = response
            .and_then(|message| workspace_protocol::decode_status(message).ok())
            .is_some_and(|(status, _, _)| status == 0);
        if !accepted {
            SYSTEM_PANEL_COMPLETED.store(false, std::sync::atomic::Ordering::Release);
            return Err(String::from("The workspace did not accept the selection."));
        }
        appcore::request_exit();
        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        use viewkit::platform::linux::preview::{Connection, Packet};
        if SYSTEM_PANEL_COMPLETED.load(std::sync::atomic::Ordering::Acquire) {
            return Ok(());
        }
        let _ = configuration;
        let socket = std::env::var_os("MOCHIOS_PREVIEW_FILE_PANEL_REPLY")
            .ok_or_else(|| "The file panel has no application connection.".to_owned())?;
        let stream =
            std::os::unix::net::UnixStream::connect(socket).map_err(|error| error.to_string())?;
        let mut connection = Connection::new(stream).map_err(|error| error.to_string())?;
        connection
            .send(Packet::FilePanelSelection {
                path: (status == 0).then(|| path.to_path_buf()),
            })
            .map_err(|error| error.to_string())?;
        loop {
            for packet in connection.poll().map_err(|error| error.to_string())? {
                if let Packet::FilePanelOperation { error } = packet {
                    if let Some(error) = error {
                        return Err(error);
                    }
                    SYSTEM_PANEL_COMPLETED.store(true, std::sync::atomic::Ordering::Release);
                    appcore::request_exit();
                    return Ok(());
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
    }
    #[cfg(not(any(target_os = "mochios", target_os = "linux")))]
    {
        let _ = (configuration, status, path);
        Err(String::from("System file panels are available on mochiOS."))
    }
}

fn parse_system_panel_argument(argument: &str) -> Option<SystemPanelConfiguration> {
    let encoded = argument.strip_prefix("--system-file-panel=")?;
    let mut fields = encoded.splitn(3, ':');
    let workspace_endpoint = fields.next()?.parse().ok()?;
    let token = decode_hex(fields.next()?)?;
    let payload = decode_hex(fields.next()?)?;
    let token: [u8; workspace_protocol::FILE_PANEL_TOKEN_LEN] = token.try_into().ok()?;
    let request = workspace_protocol::decode_file_panel_request(&payload).ok()?;
    let allowed_content_types = request
        .allowed_content_types
        .split('\x1f')
        .filter(|value| !value.is_empty())
        .map(ContentType::parse)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    Some(SystemPanelConfiguration {
        workspace_endpoint,
        token,
        mode: request.mode,
        title: request.title.to_owned(),
        initial_directory: request.initial_directory.to_owned(),
        suggested_name: request.suggested_name.to_owned(),
        allowed_content_types,
    })
}

fn decode_hex(value: &str) -> Option<Vec<u8>> {
    if value.len() % 2 != 0 {
        return None;
    }
    value
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| {
            let high = (pair[0] as char).to_digit(16)?;
            let low = (pair[1] as char).to_digit(16)?;
            Some(((high << 4) | low) as u8)
        })
        .collect()
}

fn main() -> Result<(), ViewKitError> {
    if let Some(result) = default_application::run_if_requested() { return result; }
    if let Some(configuration) =
        std::env::args().find_map(|argument| parse_system_panel_argument(&argument))
    {
        let _ = SYSTEM_PANEL.set(configuration);
        // Prevent AppCore from recursively asking workspace.service for the
        // panel it is currently implementing.
        unsafe { std::env::set_var("MOCHIOS_SYSTEM_FILE_PANEL", "1") };
        return run::<SystemPanelApp>();
    }
    run::<FilesApp>()
}

#[cfg(test)]
mod save_panel_tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use viewkit::platform::PointerButton;
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    struct Directory(PathBuf);
    impl Directory {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "files-save-panel-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn open_actions_reflect_keyboard_selection_and_allowed_file_types() {
        use viewkit::{accessibility::AccessibilityNode, draw_command::DisplayList, typography::TextMeasurer};

        let directory = Directory::new();
        fs::create_dir(directory.0.join("folder")).unwrap();
        fs::write(directory.0.join("a-note.txt"), b"not an image").unwrap();
        fs::write(directory.0.join("image.png"), b"contents are checked when opened").unwrap();
        let bounds = Rect::new(0.0, 0.0, 920.0, 640.0);
        for (mode, language, label) in [
            (workspace_protocol::FILE_PANEL_MODE_OPEN, Language::English, "Open"),
            (workspace_protocol::FILE_PANEL_MODE_EDIT, Language::Japanese, "編集用に開く"),
        ] {
            for theme in [Theme::LIGHT, Theme::DARK] {
                let panel = SystemPanelBody::new(SystemPanelConfiguration {
                    workspace_endpoint: 0,
                    token: [0; workspace_protocol::FILE_PANEL_TOKEN_LEN],
                    mode,
                    title: label.into(),
                initial_directory: directory.0.to_string_lossy().into_owned(),
                suggested_name: String::new(),
                allowed_content_types: vec![ContentType::parse("image/png").unwrap()],
                }, language);
                let mut text = TextMeasurer::new();
                let mut list = DisplayList::new();
                let mut nodes: Vec<AccessibilityNode> = Vec::new();
                // No selection, navigable folder, wrong file type, accepted image.
                for (index, enabled) in [false, true, false, true].into_iter().enumerate() {
                    if index > 0 {
                        panel.handle_event(
                            bounds,
                            &ViewEvent::ArrowRight,
                            &mut EventContext::new(&theme, &theme.typography, &mut text),
                        );
                    }
                    list.clear();
                    nodes.clear();
                    panel.paint(
                        bounds,
                        &mut PaintContext::new(&mut list, &theme, &theme.typography, &mut text)
                            .with_viewport_bounds(bounds)
                            .with_accessibility_nodes(&mut nodes),
                    );
                    let control = nodes.iter().find(|node| node.label.as_deref() == Some(label)).unwrap();
                    assert_eq!(control.enabled, enabled, "{label} selection step {index}");
                    assert_eq!(panel.can_accept(), enabled);
                }
                let mut context = EventContext::new(&theme, &theme.typography, &mut text);
                panel.handle_event(bounds, &ViewEvent::ArrowLeft, &mut context);
                panel.handle_event(bounds, &ViewEvent::ArrowLeft, &mut context);
                panel.handle_event(bounds, &ViewEvent::KeyPressed {
                    key: Key::Enter,
                    modifiers: KeyModifiers::default(),
                }, &mut context);
                assert_eq!(panel.files.current_directory(), directory.0.join("folder"));
                assert!(!panel.can_accept());
            }
        }
    }

    #[test]
    fn save_selection_distinguishes_new_existing_and_invalid_targets() {
        let directory = Directory::new();
        fs::write(directory.0.join("existing.txt"), b"original").unwrap();
        fs::create_dir(directory.0.join("folder")).unwrap();
        assert_eq!(
            save_destination(&directory.0, "new.txt", &[], Language::English).unwrap(),
            SaveDestination::New(directory.0.join("new.txt"))
        );
        assert_eq!(
            save_destination(&directory.0, "existing.txt", &[], Language::English).unwrap(),
            SaveDestination::Existing(directory.0.join("existing.txt"))
        );
        for name in ["", ".", "..", "../outside", "nul\0name", "folder"] {
            assert!(
                save_destination(&directory.0, name, &[], Language::English).is_err(),
                "{name:?}"
            );
        }
        let png = ContentType::parse("image/png").unwrap();
        assert!(save_destination(&directory.0, "existing.txt", &[png], Language::English).is_err());
        assert_eq!(
            fs::read(directory.0.join("existing.txt")).unwrap(),
            b"original"
        );
        assert!(!directory.0.join("new.txt").exists());
    }

    #[test]
    fn the_save_footer_exposes_localized_controls_without_overlapping_at_narrow_widths() {
        let directory = Directory::new();
        for (language, cancel, save, filename) in [
            (Language::English, "Cancel", "Save", "File name"),
            (Language::Japanese, "キャンセル", "保存", "ファイル名"),
        ] {
            let panel = SystemPanelBody::new(SystemPanelConfiguration {
                workspace_endpoint: 0,
                token: [0; workspace_protocol::FILE_PANEL_TOKEN_LEN],
                mode: workspace_protocol::FILE_PANEL_MODE_SAVE,
                title: "Save As".into(),
                initial_directory: directory.0.to_string_lossy().into_owned(),
                suggested_name: String::new(),
                allowed_content_types: vec![],
            }, language);
            for width in [360.0, 920.0] {
                let bounds = Rect::new(0.0, 0.0, width, 480.0);
                let theme = Theme::current();
                let mut text = viewkit::typography::TextMeasurer::new();
                let layout = panel.panel_layout(bounds, &mut MeasureContext {
                    theme: &theme,
                    typography: &theme.typography,
                    text_measurer: &mut text,
                });
                let (label, field) = layout.name.unwrap();
                assert!(field.size.width >= theme.layout.compact_form_control_width);
                assert!(label.origin.x + label.size.width <= field.origin.x);
                assert!(field.intersection(layout.cancel).is_none());
                assert!(field.intersection(layout.accept).is_none());
                assert!(layout.cancel.origin.x + layout.cancel.size.width <= layout.accept.origin.x);

                let mut list = viewkit::draw_command::DisplayList::new();
                let mut nodes = Vec::new();
                panel.paint(bounds,
                    &mut PaintContext::new(&mut list, &theme, &theme.typography, &mut text)
                        .with_viewport_bounds(bounds)
                        .with_accessibility_nodes(&mut nodes));
                for label in [cancel, save, filename] {
                    assert!(nodes.iter().any(|node| node.focusable && node.label.as_deref() == Some(label)));
                }
            }
        }
    }

    #[test]
    fn the_save_footer_uses_the_full_height_of_the_filename_field() {
        use viewkit::typography::TextMeasurer;

        let directory = Directory::new();
        for (language, theme, name) in [
            (Language::English, Theme::MATERIAL_LIGHT, "Example.txt"),
            (Language::Japanese, Theme::MATERIAL_DARK, "無題.txt"),
        ] {
            let panel = SystemPanelBody::new(SystemPanelConfiguration {
                workspace_endpoint: 0,
                token: [0; workspace_protocol::FILE_PANEL_TOKEN_LEN],
                mode: workspace_protocol::FILE_PANEL_MODE_SAVE,
                title: name.into(),
                initial_directory: directory.0.to_string_lossy().into_owned(),
                suggested_name: name.into(),
                allowed_content_types: vec![],
            }, language);
            let mut text = TextMeasurer::new();
            let mut context = MeasureContext {
                theme: &theme, typography: &theme.typography, text_measurer: &mut text,
            };
            let expected = panel.name_field.as_ref().unwrap().measure(
                Constraints::loose(Size::new(f32::INFINITY, f32::INFINITY)),
                &mut context,
            );
            for width in [360.0, 920.0] {
                let layout = panel.panel_layout(Rect::new(0., 0., width, 480.), &mut context);
                let (_, filename) = layout.name.unwrap();
                assert!(filename.size.height >= expected.height, "the save footer clipped the filename field");
                assert!(filename.intersection(layout.cancel).is_none());
                assert!(filename.intersection(layout.accept).is_none());
                assert!(layout.content.intersection(layout.footer).is_none());
            }
        }
    }

    #[test]
    fn saving_existing_file_requires_confirmation_and_escape_returns_to_picker() {
        let directory = Directory::new();
        fs::write(directory.0.join("existing.txt"), b"original").unwrap();
        let panel = SystemPanelBody::new(SystemPanelConfiguration {
            workspace_endpoint: 0,
            token: [0; workspace_protocol::FILE_PANEL_TOKEN_LEN],
            mode: workspace_protocol::FILE_PANEL_MODE_SAVE,
            title: "Save As".into(),
            initial_directory: directory.0.to_string_lossy().into_owned(),
            suggested_name: "existing.txt".into(),
            allowed_content_types: vec![],
        }, Language::Japanese);
        let bounds = Rect::new(0.0, 0.0, 920.0, 640.0);
        let theme = Theme::current();
        let mut measurer = viewkit::typography::TextMeasurer::new();
        let mut list = viewkit::draw_command::DisplayList::new();
        panel.paint(
            bounds,
            &mut PaintContext::new(&mut list, &theme, &theme.typography, &mut measurer),
        );
        let mut context = EventContext::new(&theme, &theme.typography, &mut measurer);
        let accept = panel.panel_layout(bounds, &mut context.measure_context()).accept;
        let position = Point::new(accept.origin.x + 20.0, accept.origin.y + 10.0);
        panel.handle_event(
            bounds,
            &ViewEvent::PointerPressed {
                position,
                button: PointerButton::Primary,
            },
            &mut context,
        );
        panel.handle_event(
            bounds,
            &ViewEvent::PointerReleased {
                position,
                button: PointerButton::Primary,
            },
            &mut context,
        );
        assert!(panel.overwrite.borrow().is_some());
        assert_eq!(
            fs::read(directory.0.join("existing.txt")).unwrap(),
            b"original"
        );
        panel.handle_event(
            bounds,
            &ViewEvent::KeyPressed {
                key: Key::Escape,
                modifiers: KeyModifiers::default(),
            },
            &mut context,
        );
        assert!(panel.overwrite.borrow().is_none());
        assert_eq!(panel.files.current_directory(), directory.0);
        assert_eq!(
            fs::read(directory.0.join("existing.txt")).unwrap(),
            b"original"
        );
    }

    #[test]
    fn long_overwrite_warning_scrolls_without_moving_actions() {
        use viewkit::{
            accessibility::AccessibilityRole, draw_command::{DisplayList, DrawCommand},
            typography::TextMeasurer,
        };

        let directory = Directory::new();
        for (language, mut theme, filename, cancel, replace) in [
            (
                Language::English, Theme::MATERIAL_LIGHT,
                format!("{}{}.txt", "Material-Accessibility-".repeat(8), "review"),
                "Cancel", "Replace",
            ),
            (
                Language::Japanese, Theme::MATERIAL_DARK,
                format!("{}.txt", "デザイン基盤とアクセシビリティの検証".repeat(4)),
                "キャンセル", "置き換える",
            ),
        ] {
            fs::write(directory.0.join(&filename), b"original").unwrap();
            let panel = SystemPanelBody::new(SystemPanelConfiguration {
                workspace_endpoint: 0,
                token: [0; workspace_protocol::FILE_PANEL_TOKEN_LEN],
                mode: workspace_protocol::FILE_PANEL_MODE_SAVE,
                title: "Save As".into(),
                initial_directory: directory.0.to_string_lossy().into_owned(),
                suggested_name: filename.clone(),
                allowed_content_types: vec![],
            }, language);
            let scale = 24.0 / 13.0;
            for style in [
                &mut theme.typography.title_small, &mut theme.typography.body,
                &mut theme.typography.label,
            ] {
                style.size *= scale;
                style.line_height *= scale;
                style.letter_spacing *= scale;
            }
            let bounds = Rect::new(10.0, 40.0, 370.0, 320.0);
            let mut text = TextMeasurer::new();
            let mut context = EventContext::new(&theme, &theme.typography, &mut text);
            let accept = panel.panel_layout(bounds, &mut context.measure_context()).accept;
            let position = Point::new(accept.origin.x + accept.size.width * 0.5,
                                      accept.origin.y + accept.size.height * 0.5);
            for event in [
                ViewEvent::PointerPressed { position, button: PointerButton::Primary },
                ViewEvent::PointerReleased { position, button: PointerButton::Primary },
            ] {
                panel.handle_event(bounds, &event, &mut context);
            }
            assert!(panel.overwrite.borrow().is_some());

            let observe = |text: &mut TextMeasurer| {
                let mut nodes = Vec::new();
                let mut display = DisplayList::new();
                panel.paint(
                    bounds,
                    &mut PaintContext::new(&mut display, &theme, &theme.typography, text)
                        .with_viewport_bounds(bounds)
                        .with_accessibility_nodes(&mut nodes),
                );
                let scope = nodes.iter().position(|node| node.role == AccessibilityRole::Dialog)
                    .expect("overwrite dialog must publish a focus scope");
                assert!(nodes[scope].focus_scope);
                let actions = [cancel, replace].map(|label| nodes[scope + 1..].iter()
                    .find(|node| node.role == AccessibilityRole::Button && node.label.as_deref() == Some(label))
                    .map(|node| (node.bounds, node.focusable && node.enabled)));
                let warning = display.commands().iter().find_map(|draw| match draw {
                    DrawCommand::DrawText { command }
                        if command.text.starts_with(language.text("A file with this name", "同じ名前のファイルが")) =>
                            Some(command.bounds),
                    _ => None,
                }).expect("the overwrite warning was laid out");
                (nodes[scope].bounds, warning, actions)
            };
            let (dialog, initial_warning, actions) = observe(&mut text);
            panel.handle_event(bounds, &ViewEvent::KeyPressed {
                key: Key::End, modifiers: KeyModifiers::default(),
            }, &mut EventContext::new(&theme, &theme.typography, &mut text));
            let (_, final_warning, after_scroll) = observe(&mut text);
            assert!(final_warning.origin.y < initial_warning.origin.y,
                    "the long overwrite warning cannot be read with the keyboard");
            assert_eq!(actions, after_scroll, "dialog actions must stay in place while reading");
            let [Some((cancel_bounds, true)), Some((replace_bounds, true))] = actions else {
                panic!("both overwrite actions must remain enabled and focusable");
            };
            assert!(cancel_bounds.intersection(replace_bounds).is_none());
            for action in [cancel_bounds, replace_bounds] {
                assert!(action.size.height >= theme.controls.small_height);
                assert!(action.origin.x >= dialog.origin.x && action.origin.y >= dialog.origin.y
                    && action.origin.x + action.size.width <= dialog.origin.x + dialog.size.width + 0.01
                    && action.origin.y + action.size.height <= dialog.origin.y + dialog.size.height + 0.01);
                assert!(final_warning.origin.y + final_warning.size.height <= action.origin.y);
            }
            assert_eq!(fs::read(directory.0.join(&filename)).unwrap(), b"original");
        }
    }

    #[test]
    fn save_confirmation_traps_keyboard_focus_and_returns_it_to_save() {
        use viewkit::{
            accessibility::AccessibilityNode,
            draw_command::DisplayList,
            event::EventDispatcher,
            platform::{ButtonState, PlatformEvent},
            typography::TextMeasurer,
        };

        let directory = Directory::new();
        let file = directory.0.join("existing.txt");
        fs::write(&file, b"original").unwrap();
        for (language, cancel, save, replace) in [
            (Language::English, "Cancel", "Save", "Replace"),
            (Language::Japanese, "キャンセル", "保存", "置き換える"),
        ] {
            for theme in [Theme::MATERIAL_LIGHT, Theme::MATERIAL_DARK] {
                let panel = SystemPanelBody::new(SystemPanelConfiguration {
                    workspace_endpoint: 0,
                    token: [0; workspace_protocol::FILE_PANEL_TOKEN_LEN],
                    mode: workspace_protocol::FILE_PANEL_MODE_SAVE,
                    title: save.into(),
                    initial_directory: directory.0.to_string_lossy().into_owned(),
                    suggested_name: "existing.txt".into(),
                    allowed_content_types: vec![],
                }, language);
                let bounds = Rect::new(0.0, 0.0, 920.0, 640.0);
                let paint = || {
                    let mut nodes = Vec::new();
                    let mut display = DisplayList::new();
                    let mut text = TextMeasurer::new();
                    panel.paint(
                        bounds,
                        &mut PaintContext::new(&mut display, &theme, &theme.typography, &mut text)
                            .with_viewport_bounds(bounds)
                            .with_accessibility_nodes(&mut nodes),
                    );
                    nodes
                };
                let focused_in_scope = |nodes: Vec<AccessibilityNode>| {
                    let start = nodes.iter().rposition(|node| node.focus_scope).map_or(0, |i| i + 1);
                    nodes[start..].iter().find(|node| node.focused && node.focusable)
                        .and_then(|node| node.label.clone())
                };
                let mut dispatcher = EventDispatcher::new();
                let mut text = TextMeasurer::new();
                let mut context = EventContext::new(&theme, &theme.typography, &mut text);
                let mut send = |dispatcher: &mut EventDispatcher, event| {
                    dispatcher.dispatch(&panel, bounds, &event, &mut context);
                };
                let nodes = paint();
                let save_bounds = nodes.iter().find(|node| node.label.as_deref() == Some(save))
                    .expect("save button").bounds;
                send(&mut dispatcher, PlatformEvent::Focused(true));
                dispatcher.set_accessibility_nodes(&nodes);
                send(&mut dispatcher, PlatformEvent::PointerMoved {
                    x: save_bounds.origin.x + save_bounds.size.width * 0.5,
                    y: save_bounds.origin.y + save_bounds.size.height * 0.5,
                });
                for state in [ButtonState::Pressed, ButtonState::Released] {
                    send(&mut dispatcher, PlatformEvent::PointerButton { button: PointerButton::Primary, state });
                }
                assert!(panel.overwrite.borrow().is_some());
                let nodes = paint();
                assert!(nodes.iter().any(|node| node.focus_scope));
                dispatcher.set_accessibility_nodes(&nodes);
                for (modifiers, expected) in [
                    (KeyModifiers::default(), replace),
                    (KeyModifiers::default(), cancel),
                    (KeyModifiers::from_bits(KeyModifiers::SHIFT), replace),
                ] {
                    send(&mut dispatcher, PlatformEvent::KeyPressed { key: Key::Tab, modifiers });
                    assert_eq!(
                        focused_in_scope(paint()).as_deref(), Some(expected),
                        "Tab must reach the correct overwrite action",
                    );
                }
                send(&mut dispatcher, PlatformEvent::KeyPressed {
                    key: Key::Escape, modifiers: KeyModifiers::default(),
                });
                assert!(panel.overwrite.borrow().is_none());
                dispatcher.set_accessibility_nodes(&paint());
                send(&mut dispatcher, PlatformEvent::PointerMoved { x: 24.0, y: 24.0 });
                assert_eq!(focused_in_scope(paint()).as_deref(), Some(save));
                assert_eq!(fs::read(&file).unwrap(), b"original");
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn save_rejects_symlinks_even_when_the_target_is_missing() {
        let directory = Directory::new();
        std::os::unix::fs::symlink(
            directory.0.join("missing.txt"),
            directory.0.join("link.txt"),
        )
        .unwrap();
        assert!(save_destination(&directory.0, "link.txt", &[], Language::English).is_err());
        assert!(!directory.0.join("missing.txt").exists());
    }
}
