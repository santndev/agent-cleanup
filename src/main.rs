#![windows_subsystem = "windows"]
mod core;
mod recycle;
mod storage;
#[cfg(not(feature = "store"))]
mod update;
#[cfg(not(feature = "store"))]
mod update_ui;
mod windows_fs;
use core::{effective_refs, execute, import, scan, totals, Entry, ItemOutcome, OperationReport};
use eframe::egui;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
        Arc,
    },
    thread,
};
enum Message {
    Entries(Result<Vec<Entry>, String>),
    Report(String),
    RestoreReview(Result<recycle::RestoreReview, String>),
    Restored(Result<(PathBuf, Option<Entry>), String>),
    Done,
}
#[derive(Default)]
struct App {
    #[cfg(not(feature = "store"))]
    updater: update_ui::PortableUpdate,
    brand: Option<egui::TextureHandle>,
    entries: Vec<Entry>,
    roots: Vec<PathBuf>,
    manifests: Vec<PathBuf>,
    proposal_pins: BTreeMap<PathBuf, std::fs::File>,
    pending_source: Option<(PathBuf, bool)>,
    replace_on_load: bool,
    filter: String,
    git: String,
    kind: String,
    minimum: f64,
    selected_only: bool,
    details: Option<PathBuf>,
    report_open: bool,
    table_scroll_reset: bool,
    review: Option<Vec<Entry>>,
    restore_review: Option<recycle::RestoreReview>,
    permanent: bool,
    acknowledge: bool,
    acknowledge_manual: bool,
    rx: Option<Receiver<Message>>,
    running_delete: bool,
    operation_total: usize,
    stop: Arc<AtomicBool>,
    report: Vec<String>,
    summary: Option<OperationReport>,
    outcomes: BTreeMap<PathBuf, ItemOutcome>,
    status: String,
}
fn size(n: u64) -> String {
    if n >= 1073741824 {
        format!("{:.2} GiB", n as f64 / 1073741824.)
    } else if n >= 1048576 {
        format!("{:.2} MiB", n as f64 / 1048576.)
    } else if n >= 1024 {
        format!("{:.1} KiB", n as f64 / 1024.)
    } else {
        format!("{n} B")
    }
}
fn record_results(
    entries: &mut [Entry],
    outcomes: &mut BTreeMap<PathBuf, ItemOutcome>,
    report: &OperationReport,
) {
    for entry in entries {
        let result = report.items.get(&entry.path).or_else(|| {
            report
                .items
                .iter()
                .find(|(parent, outcome)| {
                    **outcome == ItemOutcome::Deleted
                        && entry.path.starts_with(parent)
                        && std::fs::symlink_metadata(parent)
                            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
                })
                .map(|(_, outcome)| outcome)
        });
        if let Some(result) = result {
            if matches!(result, ItemOutcome::Deleted | ItemOutcome::Retained(_)) {
                if !std::fs::symlink_metadata(&entry.path)
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                {
                    continue;
                }
                entry.error = Some("Removed from original location".into());
            }
            entry.selected = false;
            outcomes.insert(entry.path.clone(), result.clone());
        }
    }
}
fn show_summary(ui: &mut egui::Ui, summary: &OperationReport, report_open: &mut bool) {
    let (deleted, failed, skipped) = summary.counts();
    let retained = summary
        .items
        .values()
        .filter(|outcome| matches!(outcome, ItemOutcome::Retained(_)))
        .count();
    let green = success_color(ui);
    let delta = match summary.net_change() {
        Some(bytes) if bytes >= 0 => format!("{} freed", size(bytes.min(u64::MAX as i128) as u64)),
        Some(bytes) => format!(
            "{} less free space",
            size((-bytes).min(u64::MAX as i128) as u64)
        ),
        None => "Free space unavailable".into(),
    };
    egui::Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .inner_margin(if ui.ctx().screen_rect().height() <= 520. {
            4
        } else {
            10
        })
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.strong("Last cleanup");
                ui.separator();
                ui.label(
                    egui::RichText::new(format!("{deleted} Deleted"))
                        .strong()
                        .color(green),
                );
                ui.label(
                    egui::RichText::new(format!(
                        "{failed} {}",
                        if failed == 1 { "Error" } else { "Errors" }
                    ))
                    .color(if failed > 0 {
                        ui.visuals().error_fg_color
                    } else {
                        ui.visuals().text_color()
                    }),
                );
                ui.label(format!("{retained} Retained"));
                ui.label(format!("{skipped} Skipped"));
                ui.separator();
                ui.label(egui::RichText::new(delta).strong()).on_hover_text(
                    "Actual disk free-space change measured before and after the operation.",
                );
                if ui.button("View report").clicked() {
                    *report_open = true;
                }
            });
        });
}
fn success_color(ui: &egui::Ui) -> egui::Color32 {
    if ui.visuals().dark_mode {
        egui::Color32::from_rgb(108, 211, 173)
    } else {
        egui::Color32::from_rgb(20, 115, 77)
    }
}
fn muted_color(ui: &egui::Ui) -> egui::Color32 {
    if ui.visuals().dark_mode {
        egui::Color32::from_rgb(167, 178, 192)
    } else {
        egui::Color32::from_rgb(82, 97, 116)
    }
}
fn theme(ctx: &egui::Context, dark: bool) {
    use egui::{Color32, FontId, TextStyle, Vec2};
    let mut style = (*ctx.style()).clone();
    style.visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    if dark {
        style.visuals.panel_fill = Color32::from_rgb(13, 22, 34);
        style.visuals.window_fill = Color32::from_rgb(22, 35, 51);
        style.visuals.faint_bg_color = Color32::from_rgb(22, 35, 51);
        style.visuals.extreme_bg_color = Color32::from_rgb(17, 21, 26);
        style.visuals.widgets.noninteractive.fg_stroke.color = Color32::from_rgb(241, 245, 249);
        style.visuals.widgets.inactive.fg_stroke.color = Color32::from_rgb(226, 232, 240);
        style.visuals.widgets.inactive.bg_fill = Color32::from_rgb(33, 49, 66);
        style.visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(33, 49, 66);
        style.visuals.widgets.hovered.bg_fill = Color32::from_rgb(44, 64, 83);
        style.visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(44, 64, 83);
        style.visuals.selection.bg_fill = Color32::from_rgb(31, 80, 85);
    } else {
        style.visuals.panel_fill = Color32::from_rgb(247, 249, 252);
        style.visuals.window_fill = Color32::WHITE;
        style.visuals.selection.bg_fill = Color32::from_rgb(213, 238, 235);
        style.visuals.faint_bg_color = Color32::from_rgb(235, 240, 246);
    }
    style.spacing.item_spacing = Vec2::new(8., 5.);
    style.spacing.scroll.floating = false;
    style.visuals.window_corner_radius = egui::CornerRadius::same(12);
    style.visuals.error_fg_color = if dark {
        Color32::from_rgb(255, 155, 151)
    } else {
        Color32::from_rgb(166, 37, 42)
    };
    style.spacing.button_padding = Vec2::new(10., 5.);
    style.spacing.interact_size.y = 34.;
    style.visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(3);
    style.visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(3);
    style.visuals.widgets.active.corner_radius = egui::CornerRadius::same(3);
    style.visuals.widgets.open.corner_radius = egui::CornerRadius::same(3);
    style.visuals.widgets.open.bg_fill = style.visuals.window_fill;
    style.visuals.widgets.open.weak_bg_fill = style.visuals.window_fill;
    for (text, points) in [
        (TextStyle::Heading, 20.),
        (TextStyle::Body, 14.),
        (TextStyle::Button, 13.5),
        (TextStyle::Small, 12.),
    ] {
        style.text_styles.insert(text, FontId::proportional(points));
    }
    ctx.set_style(style);
}
fn install_fonts(ctx: &egui::Context) {
    let Some(windows) = std::env::var_os("WINDIR") else {
        return;
    };
    if let Ok(data) = std::fs::read(PathBuf::from(windows).join("Fonts").join("segoeui.ttf")) {
        let mut fonts = egui::FontDefinitions::default();
        fonts
            .font_data
            .insert("Windows UI".into(), egui::FontData::from_owned(data).into());
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "Windows UI".into());
        ctx.set_fonts(fonts);
    }
}
fn all_selected(entries: &[Entry]) -> bool {
    entries.iter().any(|e| e.error.is_none())
        && entries
            .iter()
            .filter(|e| e.error.is_none())
            .all(|e| e.selected)
}
fn toggle_all(entries: &mut [Entry]) {
    let select = !all_selected(entries);
    for entry in entries {
        entry.selected = select && entry.error.is_none();
    }
}
fn tail_path(path: &std::path::Path, max_chars: usize) -> String {
    let text = path.to_string_lossy();
    let count = text.chars().count();
    if count <= max_chars {
        text.into_owned()
    } else {
        format!(
            "…{}",
            text.chars()
                .skip(count.saturating_sub(max_chars.saturating_sub(1)))
                .collect::<String>()
        )
    }
}
impl App {
    fn load(&mut self, path: PathBuf, json: bool) {
        if json {
            match storage::pin_proposal(&path) {
                Ok(Some(file)) => {
                    self.proposal_pins.insert(path.clone(), file);
                }
                Ok(None) => {}
                Err(error) => {
                    self.status = format!("Unable to retain proposal: {error}");
                    return;
                }
            }
        }
        let (tx, rx) = mpsc::channel();
        self.pending_source = Some((path.clone(), json));
        self.replace_on_load = false;
        self.rx = Some(rx);
        self.status = "Analyzing workspace…".into();
        thread::spawn(move || {
            let _ = storage::prune_proposals();
            let _ = tx.send(Message::Entries(if json {
                import(&path)
            } else {
                scan(&path)
            }));
        });
    }
    fn begin(&mut self, entries: Vec<Entry>) {
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.report.clear();
        self.summary = None;
        self.stop = Arc::new(AtomicBool::new(false));
        self.running_delete = true;
        self.operation_total = entries.len();
        let stop = self.stop.clone();
        let permanent = self.permanent;
        thread::spawn(move || {
            execute(entries, permanent, stop, |line| {
                let _ = tx.send(Message::Report(line));
            });
            let _ = tx.send(Message::Done);
        });
    }
    fn poll(&mut self) {
        let mut finished = false;
        if let Some(rx) = &self.rx {
            for message in rx.try_iter() {
                match message {
                    Message::Entries(result) => {
                        match result {
                            Ok(entries) => {
                                self.table_scroll_reset = true;
                                let previous = if self.replace_on_load {
                                    std::mem::take(&mut self.entries)
                                } else {
                                    Vec::new()
                                };
                                if let Some((path, json)) = self.pending_source.take() {
                                    let sources = if json {
                                        &mut self.manifests
                                    } else {
                                        &mut self.roots
                                    };
                                    if !sources.contains(&path) {
                                        sources.push(path);
                                    }
                                }
                                for mut entry in entries {
                                    if entry.error.is_none()
                                        || (matches!(
                                            self.outcomes.get(&entry.path),
                                            Some(ItemOutcome::Deleted | ItemOutcome::Retained(_))
                                        ) && !std::fs::symlink_metadata(&entry.path)
                                            .is_err_and(|error| {
                                                error.kind() == std::io::ErrorKind::NotFound
                                            }))
                                    {
                                        self.outcomes.remove(&entry.path);
                                    }
                                    let previous_choice = previous
                                        .iter()
                                        .chain(self.entries.iter())
                                        .find(|e| e.path == entry.path)
                                        .map(|e| {
                                            e.selected && (!e.recommended || entry.recommended)
                                        });
                                    entry.selected = entry.error.is_none()
                                        && previous_choice.unwrap_or(entry.recommended);
                                    self.entries.retain(|e| e.path != entry.path);
                                    self.entries.push(entry);
                                }
                                self.status = format!("{} items available", self.entries.len());
                                if self.summary.is_none() {
                                    if let Some(lines) = core::matching_report(&self.entries) {
                                        let summary = OperationReport::parse(&lines);
                                        record_results(
                                            &mut self.entries,
                                            &mut self.outcomes,
                                            &summary,
                                        );
                                        self.report = lines;
                                        self.summary = Some(summary);
                                        self.status = "Previous cleanup report loaded".into();
                                    }
                                } else if let Some(summary) = &self.summary {
                                    record_results(&mut self.entries, &mut self.outcomes, summary);
                                }
                                if self.replace_on_load {
                                    self.entries.retain(|entry| {
                                        !matches!(
                                            self.outcomes.get(&entry.path),
                                            Some(ItemOutcome::Deleted | ItemOutcome::Retained(_))
                                        ) || !std::fs::symlink_metadata(&entry.path).is_err_and(
                                            |error| error.kind() == std::io::ErrorKind::NotFound,
                                        )
                                    });
                                    self.status = format!("{} items available", self.entries.len());
                                }
                            }
                            Err(error) => {
                                if let Some((path, true)) = self.pending_source.take() {
                                    if !self.manifests.contains(&path) {
                                        self.proposal_pins.remove(&path);
                                    }
                                }
                                self.status = error;
                            }
                        }
                        finished = true;
                    }
                    Message::Report(line) => self.report.push(line),
                    Message::RestoreReview(result) => {
                        match result {
                            Ok(review) => {
                                self.status = "Recovery review ready".into();
                                self.restore_review = Some(review);
                            }
                            Err(error) => self.status = error,
                        }
                        finished = true;
                    }
                    Message::Restored(result) => {
                        self.status = match result {
                            Ok((path, updated)) => {
                                self.outcomes.remove(&path);
                                if let Some(updated) = updated {
                                    if let Some(entry) =
                                        self.entries.iter_mut().find(|entry| entry.path == path)
                                    {
                                        *entry = updated;
                                    }
                                }
                                format!("Restored: {}", path.display())
                            }
                            Err(error) => format!("Restore incomplete: {error}"),
                        };
                        finished = true;
                    }
                    Message::Done => {
                        self.running_delete = false;
                        self.status = match storage::save_report(&self.report) {
                            Ok(()) => "Operation complete. Report saved locally.".into(),
                            Err(e) => format!("Operation complete. Could not save report: {e}"),
                        };
                        let summary = OperationReport::parse(&self.report);
                        if summary.counts().1 > 0 {
                            self.status =
                                "Cleanup completed with errors. View report for details.".into();
                        }
                        record_results(&mut self.entries, &mut self.outcomes, &summary);
                        self.summary = Some(summary);
                        for e in &mut self.entries {
                            e.selected = false;
                        }
                        finished = true;
                    }
                }
            }
        }
        if finished {
            self.rx = None;
        }
    }
}
fn entry_kind(entry: &Entry) -> &'static str {
    match entry.stamp.as_ref() {
        Some(stamp) if stamp.directory => "Folder",
        Some(_) => "File",
        None => "Unknown",
    }
}
fn entry_status(entry: &Entry, outcome: Option<&ItemOutcome>) -> (String, String) {
    match outcome {
        Some(ItemOutcome::Deleted) => (
            "Deleted".into(),
            "Confirmed success in operation report".into(),
        ),
        Some(ItemOutcome::Retained(path)) => ("Retained".into(), path.display().to_string()),
        Some(ItemOutcome::Failed(reason)) => ("Error".into(), reason.clone()),
        Some(ItemOutcome::Skipped(reason)) => ("Skipped".into(), reason.clone()),
        None => match &entry.error {
            Some(reason) => ("Blocked".into(), reason.clone()),
            None => (entry.git.clone(), entry.git.clone()),
        },
    }
}
fn status_color(ui: &egui::Ui, label: &str) -> egui::Color32 {
    match label {
        "Deleted" | "Retained" | "Ignored" => success_color(ui),
        "Blocked" | "Error" => ui.visuals().error_fg_color,
        "Skipped" => {
            if ui.visuals().dark_mode {
                egui::Color32::from_rgb(244, 192, 113)
            } else {
                egui::Color32::from_rgb(150, 94, 15)
            }
        }
        _ => muted_color(ui),
    }
}
fn table_cell(ui: &mut egui::Ui, width: f32, height: f32, contents: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(
        egui::vec2(width, height),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 2.;
            contents(ui);
        },
    );
}
fn row_action(ui: &mut egui::Ui, label: &str, folder: bool, enabled: bool) -> egui::Response {
    let response = ui.add_enabled(
        enabled,
        egui::Button::new("")
            .min_size(egui::vec2(28., 28.))
            .corner_radius(5),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let center = response.rect.center();
    let color = ui.style().interact(&response).fg_stroke.color;
    let stroke = egui::Stroke::new(1.5_f32, color);
    if folder {
        let p = |x, y| center + egui::vec2(x, y);
        ui.painter().add(egui::Shape::line(
            vec![
                p(-8., 6.),
                p(-8., -6.),
                p(-2., -6.),
                p(1., -3.),
                p(8., -3.),
                p(8., 6.),
                p(-8., 6.),
            ],
            stroke,
        ));
    } else {
        ui.painter().circle_stroke(center, 8., stroke);
        ui.painter()
            .circle_filled(center + egui::vec2(0., -4.), 1., color);
        ui.painter().line_segment(
            [center + egui::vec2(0., -1.), center + egui::vec2(0., 4.)],
            stroke,
        );
    }
    response.on_hover_text(label)
}

fn open_containing_folder(path: &std::path::Path) -> Result<(), String> {
    windows_fs::validate_path(path)?;
    let parent = path.parent().ok_or("No containing folder")?;
    if !parent.is_dir() {
        return Err("Containing folder is unavailable".into());
    }
    let windows = std::env::var_os("WINDIR").ok_or("Windows directory unavailable")?;
    std::process::Command::new(PathBuf::from(windows).join("explorer.exe"))
        .arg(parent)
        .spawn()
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn primary_button(label: &str, enabled: bool) -> egui::Button<'_> {
    let text = egui::RichText::new(label).strong();
    let text = if enabled {
        text.color(egui::Color32::WHITE)
    } else {
        text
    };
    let mut button = egui::Button::new(text)
        .corner_radius(6)
        .min_size(egui::vec2(130., 34.));
    if enabled {
        button = button.fill(egui::Color32::from_rgb(15, 112, 113));
    }
    button
}
impl App {
    fn prepare_restore(&mut self, path: PathBuf) {
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.status = "Reviewing recovery contents…".into();
        thread::spawn(move || {
            let _ = tx.send(Message::RestoreReview(recycle::review_restore(&path)));
        });
    }

    fn begin_restore(&mut self, review: recycle::RestoreReview) {
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.status = "Restoring reviewed contents…".into();
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.path == review.destination)
            .cloned();
        thread::spawn(move || {
            let result = recycle::restore_reviewed(&review).map(|path| {
                let updated = entry.map(|entry| {
                    let mut updated = core::inspect(&entry.workspace, &path, entry.reason);
                    updated.proposal = entry.proposal;
                    updated
                });
                (path, updated)
            });
            let _ = tx.send(Message::Restored(result));
        });
    }

    fn rescan(&mut self) {
        let roots = self.roots.clone();
        let manifests = self.manifests.clone();
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.status = "Rescanning…".into();
        self.replace_on_load = true;
        thread::spawn(move || {
            let _ = storage::prune_proposals();
            let result = roots
                .iter()
                .map(|p| scan(p))
                .chain(manifests.iter().map(|p| import(p)))
                .collect::<Result<Vec<_>, _>>()
                .map(|v| v.into_iter().flatten().collect());
            let _ = tx.send(Message::Entries(result));
        });
    }
    fn source_label(&self) -> String {
        if self.manifests.len() + self.roots.len() == 1 {
            if let Some(path) = self.manifests.first() {
                return format!(
                    "Proposal · {}",
                    path.file_name().unwrap_or_default().to_string_lossy()
                );
            }
            if let Some(path) = self.roots.first() {
                return path.display().to_string();
            }
        }
        let count = self.manifests.len() + self.roots.len();
        if count == 0 {
            "No workspace loaded".into()
        } else {
            format!("{count} loaded sources")
        }
    }
    fn copy_agent_prompt(&mut self, ctx: &egui::Context) {
        ctx.copy_text("Review this workspace for cleanup using https://github.com/santndev/agent-cleanup/blob/main/AI-QUICKSTART.md. If AgentCleanup is not installed, download the official portable release, verify its SHA-256 and launch it. Analyze read-only, create a proposal and open it for my review. Stop before confirming cleanup.".into());
        self.status = "Prompt copied. Paste it into your coding agent.".into();
    }
    fn show_source_actions(&mut self, ui: &mut egui::Ui, idle: bool) {
        let ctx = ui.ctx().clone();
        if ui
            .add_enabled(
                idle && (!self.roots.is_empty() || !self.manifests.is_empty()),
                egui::Button::new("Rescan"),
            )
            .clicked()
        {
            self.rescan();
        }
        if ui
            .add_enabled(idle, egui::Button::new("Choose workspace"))
            .clicked()
        {
            if let Some(path) = rfd::FileDialog::new().pick_folder() {
                self.load(path, false);
            }
        }
        if ui
            .add_enabled(
                idle,
                primary_button("Copy prompt for my coding agent", idle),
            )
            .clicked()
        {
            self.copy_agent_prompt(&ctx);
        }
    }
    fn show_utility_actions(&mut self, ui: &mut egui::Ui, idle: bool) {
        let ctx = ui.ctx().clone();
        if ui
            .button(if ctx.style().visuals.dark_mode {
                "Light theme"
            } else {
                "Dark theme"
            })
            .clicked()
        {
            theme(&ctx, !ctx.style().visuals.dark_mode);
        }
        ui.add_enabled_ui(idle, |ui| {
            ui.menu_button("More actions", |ui| {
                #[cfg(not(feature = "store"))]
                if ui.button("Check for updates").clicked() {
                    ui.close_menu();
                    self.status = "Checking for updates...".into();
                    self.updater.check(false);
                }
                if ui.button("Import JSON").clicked() {
                    ui.close_menu();
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("Proposal", &["json"])
                        .pick_file()
                    {
                        self.load(path, true);
                    }
                }
                #[cfg(not(feature = "store"))]
                if ui
                    .button("Local caches")
                    .on_hover_text("Scan supported developer caches in your LocalAppData folder")
                    .clicked()
                {
                    ui.close_menu();
                    match core::local_app_data() {
                        Ok(path) => self.load(path, false),
                        Err(error) => self.status = error,
                    }
                }
            });
        });

        ui.add_enabled_ui(idle, |ui| {
            ui.menu_button("Restore from recovery", |ui| {
                if ui.button("Restore file").clicked() {
                    ui.close_menu();
                    if let Some(path) = rfd::FileDialog::new().pick_file() {
                        self.prepare_restore(path);
                    }
                }
                if ui.button("Restore folder").clicked() {
                    ui.close_menu();
                    if let Some(path) = rfd::FileDialog::new().pick_folder() {
                        self.prepare_restore(path);
                    }
                }
            });
        });
    }
    fn show_toolbar(&mut self, ctx: &egui::Context, idle: bool) {
        if self.brand.is_none() {
            let icon = eframe::icon_data::from_png_bytes(include_bytes!(
                "../assets/AgentCleanup-icon.png"
            ))
            .expect("Brand icon");
            self.brand = Some(ctx.load_texture(
                "agentcleanup-brand",
                egui::ColorImage::from_rgba_unmultiplied(
                    [icon.width as usize, icon.height as usize],
                    &icon.rgba,
                ),
                egui::TextureOptions::LINEAR,
            ));
        }
        egui::TopBottomPanel::top("toolbar")
            .frame(egui::Frame::central_panel(&ctx.style()).inner_margin(10))
            .show(ctx, |ui| {
                let loaded = !self.manifests.is_empty()
                    || !self.roots.is_empty()
                    || !self.entries.is_empty();
                let wide = ui.available_width() >= 1080.;
                ui.horizontal(|ui| {
                    let source = if loaded {
                        self.source_label()
                    } else {
                        "No proposal open".into()
                    };
                    if let Some(brand) = &self.brand {
                        ui.image((brand.id(), egui::vec2(34., 34.)));
                    }
                    ui.vertical(|ui| {
                        ui.set_width(180.);
                        ui.heading("AgentCleanup");
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&source).small().color(muted_color(ui)),
                            )
                            .truncate(),
                        )
                        .on_hover_text(&source);
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        self.show_utility_actions(ui, idle);
                        if loaded && wide {self.show_source_actions(ui,idle);}
                    });
                });
                if loaded && !wide {
                    ui.add_space(3.);
                    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(),34.), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        self.show_source_actions(ui, idle);
                    });
                }
                if !loaded {
                    if !self.status.is_empty() {
                        ui.label(&self.status);
                    }
                    return;
                }
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    let filters = usize::from(!self.kind.is_empty())
                        + usize::from(!self.git.is_empty())
                        + usize::from(self.minimum > 0.);
                    let eligible = self.entries.iter().filter(|e| e.error.is_none()).count();
                    let label = if all_selected(&self.entries) {
                        "Unselect All"
                    } else {
                        "Select All"
                    };
                    if ui
                        .add_enabled(
                            idle && eligible > 0,
                            egui::Button::new(label).min_size(egui::vec2(112., 0.)),
                        )
                        .on_hover_text("Applies to all eligible items, including filtered rows. Click any row to select or unselect; right-click for details.")
                        .clicked()
                    {
                        toggle_all(&mut self.entries);
                        if self.selected_only {
                            self.table_scroll_reset = true;
                        }
                    }
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut self.filter)
                                .hint_text("Search filename or path…")
                                .desired_width(215.),
                        )
                        .changed()
                    {
                        self.table_scroll_reset = true;
                    }
                    let old_filters = (self.kind.clone(), self.git.clone(), self.minimum);
                    ui.menu_button(
                        if filters == 0 {
                            "Filters".into()
                        } else {
                            format!("Filters ({filters})")
                        },
                        |ui| {
                            ui.label("File type");
                            egui::ComboBox::from_id_salt("kind")
                                .selected_text(if self.kind.is_empty() {
                                    "All types"
                                } else {
                                    &self.kind
                                })
                                .show_ui(ui, |ui| {
                                    for k in ["", "File", "Folder", "Unknown"] {
                                        ui.selectable_value(
                                            &mut self.kind,
                                            k.into(),
                                            if k.is_empty() { "All types" } else { k },
                                        );
                                    }
                                });
                            ui.label("Git status");
                            egui::ComboBox::from_id_salt("git")
                                .selected_text(if self.git.is_empty() {
                                    "All Git states"
                                } else {
                                    &self.git
                                })
                                .show_ui(ui, |ui| {
                                    for k in [
                                        "",
                                        "Tracked",
                                        "Ignored",
                                        "Untracked",
                                        "Outside Git",
                                        "Unknown",
                                    ] {
                                        ui.selectable_value(
                                            &mut self.git,
                                            k.into(),
                                            if k.is_empty() { "All Git states" } else { k },
                                        );
                                    }
                                });
                            ui.label("Minimum size (MiB)");
                            ui.add(egui::DragValue::new(&mut self.minimum).range(0.0..=1000000.));
                            if ui.button("Reset filters").clicked() {
                                self.kind.clear();
                                self.git.clear();
                                self.minimum = 0.;
                                self.selected_only = false;
                                ui.close_menu();
                            }
                        },
                    );
                    if ui
                        .checkbox(&mut self.selected_only, "Selected only")
                        .changed()
                        || old_filters != (self.kind.clone(), self.git.clone(), self.minimum)
                    {
                        self.table_scroll_reset = true;
                    }
                    ui.separator();
                    ui.label(
                        egui::RichText::new(&self.status)
                            .small()
                            .color(muted_color(ui)),
                    );
                });
            });
    }
    fn show_footer(&mut self, ctx: &egui::Context, idle: bool) {
        egui::TopBottomPanel::bottom("footer")
            .frame(
                egui::Frame::central_panel(&ctx.style())
                    .fill(ctx.style().visuals.faint_bg_color)
                    .inner_margin(10),
            )
            .show(ctx, |ui| {
                if self.running_delete {
                    ui.horizontal(|ui| {
                        if ui.button("Stop before next item").clicked() {
                            self.stop.store(true, Ordering::Relaxed);
                        }
                        let n = self
                            .report
                            .iter()
                            .filter(|line| line.contains(" | "))
                            .count();
                        ui.add(
                            egui::ProgressBar::new(n as f32 / self.operation_total.max(1) as f32)
                                .text(format!("{n}/{} items", self.operation_total)),
                        );
                    });
                    return;
                }
                let selected = effective_refs(&self.entries);
                let count = selected.len();
                let by_drive = totals(selected.iter().copied());
                let total = by_drive.values().sum::<u64>();
                let mut review = false;
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_max_width((ui.available_width() - 370.).max(140.));
                        ui.label(
                            egui::RichText::new(format!("{count} selected · {}", size(total)))
                                .strong()
                                .size(17.),
                        );
                        let detail = if by_drive.is_empty() {
                            "Estimated logical size".into()
                        } else {
                            format!(
                                "Estimated · {}",
                                by_drive
                                    .iter()
                                    .map(|(d, n)| format!("{d} {}", size(*n)))
                                    .collect::<Vec<_>>()
                                    .join("  ")
                            )
                        };
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(detail).small().color(muted_color(ui)),
                            )
                            .truncate(),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        review = ui
                            .add_enabled(
                                idle && count > 0,
                                primary_button("Review selected", idle && count > 0),
                            )
                            .clicked();
                        ui.separator();
                        ui.add_enabled_ui(idle, |ui| {
                            ui.radio_value(&mut self.permanent, true, "Permanent")
                                .on_hover_text(
                                    "Permanently delete after a separate acknowledgement.",
                                );
                            ui.radio_value(&mut self.permanent, false, "Recoverable")
                                .on_hover_text(
                                    "Retain reviewed files and folders in a protected sibling recovery folder; disk space is unchanged.",
                                );
                        });
                    });
                });
                if review {
                    self.review = Some(selected.into_iter().cloned().collect());
                    self.acknowledge = false;
                    self.acknowledge_manual = false;
                }
            });
    }
    fn show_handoff(&mut self, ui: &mut egui::Ui, idle: bool) {
        let mut restore = None;
        if self
            .outcomes
            .values()
            .any(|o| matches!(o, ItemOutcome::Retained(_)))
        {
            ui.horizontal(|ui| {
                ui.colored_label(success_color(ui), "Recovery available");
                ui.add_enabled_ui(idle, |ui| {
                    ui.menu_button("Restore retained", |ui| {
                        ui.set_max_width(500.);
                        egui::ScrollArea::vertical()
                            .max_height(230.)
                            .show(ui, |ui| {
                                for (original, outcome) in &self.outcomes {
                                    if let ItemOutcome::Retained(path) = outcome {
                                        if ui
                                            .add_enabled(
                                                path.exists(),
                                                egui::Button::new(original.display().to_string())
                                                    .wrap(),
                                            )
                                            .on_hover_text(original.display().to_string())
                                            .clicked()
                                        {
                                            restore = Some(path.clone());
                                            ui.close_menu();
                                        }
                                    }
                                }
                            });
                    });
                });
                if ui.ctx().screen_rect().height() > 520. {
                    ui.small("Choose an item to review its destination before restoring.");
                }
            });
        }
        if let Some(path) = restore {
            self.prepare_restore(path);
        }
        if self.entries.is_empty() || self.manifests.is_empty() {
            return;
        }
        let pending = self.entries.iter().filter(|e| {
            !matches!(
                self.outcomes.get(&e.path),
                Some(ItemOutcome::Deleted | ItemOutcome::Retained(_))
            )
        });
        let blocked = pending.clone().filter(|e| e.error.is_some()).count();
        let verified = pending
            .clone()
            .filter(|e| e.recommended && e.error.is_none())
            .count();
        let manual = pending.count() - verified - blocked;
        let scope = if self.manifests.len() == 1 && self.roots.is_empty() {
            self.entries
                .iter()
                .find_map(|e| e.proposal.as_deref())
                .cloned()
                .unwrap_or_default()
        } else {
            format!(
                "{} proposals and {} workspace scans",
                self.manifests.len(),
                self.roots.len()
            )
        };
        egui::Frame::new()
            .fill(ui.visuals().faint_bg_color)
            .corner_radius(7.)
            .inner_margin(7)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let compact = ui.ctx().screen_rect().height() <= 520.;
                if !compact {
                    ui.horizontal(|ui| {
                        ui.strong("Proposal");
                        ui.add(egui::Label::new(&scope).truncate())
                            .on_hover_text(&scope);
                    });
                }
                ui.horizontal_wrapped(|ui| {
                    if compact {
                        ui.small("Proposal checks").on_hover_text(&scope);
                    } else {
                        ui.small("Remaining checks");
                    }
                    ui.colored_label(success_color(ui), format!("{verified} recognized"));
                    ui.separator();
                    ui.label(format!("{manual} need manual review"));
                    ui.separator();
                    ui.colored_label(
                        if blocked == 0 {
                            muted_color(ui)
                        } else {
                            ui.visuals().error_fg_color
                        },
                        format!("{blocked} blocked"),
                    );
                    ui.separator();
                    if !compact {
                        ui.small("Agent details are self-reported.");
                    }
                });
            });
        ui.add_space(6.);
    }
    fn show_table(&mut self, ui: &mut egui::Ui, idle: bool) {
        let filter = self.filter.to_lowercase();
        let visible: Vec<usize> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(index, e)| {
                let matches = (!self.selected_only || e.selected)
                    && (filter.is_empty()
                        || e.path.to_string_lossy().to_lowercase().contains(&filter))
                    && (self.git.is_empty() || e.git == self.git)
                    && (self.kind.is_empty() || entry_kind(e) == self.kind)
                    && e.stamp.as_ref().map_or(0, |s| s.bytes) as f64 / 1048576. >= self.minimum;
                matches.then_some(index)
            })
            .collect();
        if let Some(blocked) = visible.iter().map(|i| &self.entries[*i]).find(|e| {
            e.error.is_some()
                && !self.outcomes.contains_key(&e.path)
                && (self.manifests.is_empty() || visible.len() == 1)
        }) {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(ui.visuals().error_fg_color, "Some items are blocked.");
                ui.small("Click a blocked row for details.");
                if ui.button("View details").clicked() {
                    self.details = Some(blocked.path.clone());
                }
            });
        }
        if visible.len() == 1 {
            let e = &self.entries[visible[0]];
            if e.error.is_none() && !e.recommended {
                ui.label("Manual review required. Select the item, then review its exact scope.");
            }
        }
        if visible.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() * 0.13).clamp(16., 64.));
                if self.entries.is_empty() && self.manifests.is_empty() && self.roots.is_empty() {
                    if let Some(brand) = &self.brand {
                        ui.image((brand.id(), egui::vec2(84., 84.)));
                    }
                    ui.add_space(8.);
                    ui.heading("Review cleanup with your AI agent");
                    ui.label(
                        egui::RichText::new(
                            "Prepare a proposal, review the files, and confirm once.",
                        )
                        .color(muted_color(ui)),
                    );
                    ui.add_space(16.);
                    if ui
                        .add_enabled(
                            idle,
                            primary_button("Copy prompt for my coding agent", idle),
                        )
                        .clicked()
                    {
                        self.copy_agent_prompt(ui.ctx());
                    }
                    ui.add_space(5.);
                    ui.label(
                        egui::RichText::new(
                            "Paste into Codex, Claude Code or another local coding agent.",
                        )
                        .small()
                        .color(muted_color(ui)),
                    );
                    ui.add_space(12.);
                    if ui
                        .add_enabled(idle, egui::Button::new("Choose workspace"))
                        .clicked()
                    {
                        if let Some(path) = rfd::FileDialog::new().pick_folder() {
                            self.load(path, false);
                        }
                    }
                } else {
                    ui.heading(if self.entries.is_empty() {
                        "No remaining items"
                    } else {
                        "No matching items"
                    });
                    ui.label(
                        egui::RichText::new("Choose another workspace or adjust filters.")
                            .color(muted_color(ui)),
                    );
                }
            });
            return;
        }
        let width =
            ui.available_width() - ui.spacing().scroll.bar_width - 5. * ui.spacing().item_spacing.x;
        let reason = (width * 0.25).clamp(125., 340.);
        let columns = [
            40.,
            (width - reason - 324.).max(120.),
            92.,
            reason,
            120.,
            72.,
        ];
        let labels = [
            "",
            "File / folder",
            "Size / type",
            "Reason / assessment",
            "Status",
            "Actions",
        ];
        egui::Frame::new()
            .fill(ui.visuals().faint_bg_color)
            .inner_margin(egui::Margin::symmetric(4, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (w, label) in columns.into_iter().zip(labels) {
                        table_cell(ui, w, 19., |ui| {
                            ui.label(
                                egui::RichText::new(label)
                                    .small()
                                    .strong()
                                    .color(muted_color(ui)),
                            );
                        });
                    }
                });
            });
        ui.spacing_mut().item_spacing.y = 0.;
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("files")
            .auto_shrink([false, false]);
        if self.table_scroll_reset {
            scroll = scroll.vertical_scroll_offset(0.);
            self.table_scroll_reset = false;
        }
        scroll.show_rows(ui, 48., visible.len(), |ui, range| {
            for offset in range {
                let index = visible[offset];
                let outcome = self.outcomes.get(&self.entries[index].path);
                let e = &mut self.entries[index];
                let (label, detail) = entry_status(e, outcome);
                let path = e.path.display().to_string();
                let name = e
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let folder = tail_path(
                    e.path.parent().unwrap_or(&e.path),
                    (columns[1] / 6.7) as usize,
                );
                let fill = if e.selected {
                    ui.visuals().selection.bg_fill
                } else if offset % 2 == 0 {
                    ui.visuals().faint_bg_color
                } else {
                    ui.visuals().panel_fill
                };
                let rect = egui::Rect::from_min_size(
                    ui.cursor().min,
                    egui::vec2(ui.available_width(), 48.),
                );
                ui.painter().rect_filled(rect, 0., fill);
                ui.push_id(index, |ui| {
                    let mut actions_left = rect.max.x;
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), 48.),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.set_min_height(48.);
                            ui.allocate_ui_with_layout(
                                egui::vec2(columns[0], 36.),
                                egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
                                |ui| {
                                    ui.add_enabled_ui(idle && e.error.is_none(), |ui| {
                                        ui.add(egui::Checkbox::without_text(&mut e.selected))
                                            .widget_info(|| {
                                                egui::WidgetInfo::selected(
                                                    egui::WidgetType::Checkbox,
                                                    idle && e.error.is_none(),
                                                    e.selected,
                                                    format!("Select {name}"),
                                                )
                                            });
                                    });
                                },
                            );
                            table_cell(ui, columns[1], 36., |ui| {
                                ui.add(
                                    egui::Label::new(egui::RichText::new(&name).strong())
                                        .truncate(),
                                )
                                .on_hover_text(&path);
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(folder).small().color(muted_color(ui)),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(&path);
                            });
                            table_cell(ui, columns[2], 36., |ui| {
                                ui.strong(
                                    e.stamp
                                        .as_ref()
                                        .map(|s| size(s.bytes))
                                        .unwrap_or_else(|| "—".into()),
                                );
                                ui.label(
                                    egui::RichText::new(entry_kind(e))
                                        .small()
                                        .color(muted_color(ui)),
                                );
                            });
                            table_cell(ui, columns[3], 36., |ui| {
                                if matches!(label.as_str(), "Blocked" | "Error" | "Skipped") {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(&detail)
                                                .color(ui.visuals().error_fg_color),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(&detail);
                                    ui.small(if label == "Blocked" {
                                        "Protected item"
                                    } else {
                                        "Operation details"
                                    });
                                    return;
                                }
                                let (category, reason) =
                                    e.reason.split_once(" | ").unwrap_or(("", &e.reason));
                                ui.add(egui::Label::new(reason).truncate())
                                    .on_hover_text(&e.reason);
                                if e.error.is_none() {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(if e.recommended {
                                                "Recognized project cache"
                                            } else {
                                                "Manual review required"
                                            })
                                            .small()
                                            .color(
                                                if e.recommended {
                                                    success_color(ui)
                                                } else {
                                                    muted_color(ui)
                                                },
                                            ),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(&e.reason);
                                } else if matches!(label.as_str(), "Deleted" | "Retained") {
                                    ui.small(if label == "Retained" {
                                        "Ready for restore"
                                    } else {
                                        "Cleanup complete"
                                    });
                                } else if !category.is_empty() {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(category)
                                                .small()
                                                .color(muted_color(ui)),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(&e.reason);
                                }
                            });
                            table_cell(ui, columns[4], 36., |ui| {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(&label)
                                            .strong()
                                            .color(status_color(ui, &label)),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(&detail);
                                if label != detail && label != "Blocked" {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(&detail)
                                                .small()
                                                .color(muted_color(ui)),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(&detail);
                                }
                            });
                            actions_left = ui.cursor().min.x;
                            ui.allocate_ui_with_layout(
                                egui::vec2(columns[5], 36.),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    if row_action(ui, "Details", false, idle).clicked() {
                                        self.details = Some(e.path.clone());
                                    }
                                    let retained = match outcome {
                                        Some(ItemOutcome::Retained(p)) if p.exists() => Some(p),
                                        _ => None,
                                    };
                                    let location = retained.unwrap_or(&e.path);
                                    let label = if retained.is_some() {
                                        "Open recovery folder"
                                    } else {
                                        "Open containing folder"
                                    };
                                    if row_action(
                                        ui,
                                        label,
                                        true,
                                        idle && location.parent().is_some(),
                                    )
                                    .clicked()
                                    {
                                        self.status = match open_containing_folder(location) {
                                            Ok(()) => "Opened containing folder".into(),
                                            Err(error) => format!("Could not open folder: {error}"),
                                        };
                                    }
                                },
                            );
                        },
                    );
                    let cell_rect = egui::Rect::from_min_max(
                        egui::pos2(
                            rect.min.x + columns[0] + ui.spacing().item_spacing.x,
                            rect.min.y,
                        ),
                        egui::pos2(actions_left, rect.max.y),
                    )
                    .intersect(ui.clip_rect());
                    let row = ui.interact(
                        cell_rect,
                        ui.id().with(("select-cells", index)),
                        egui::Sense::click(),
                    );
                    if idle && row.clicked() {
                        if e.error.is_none() {
                            e.selected = !e.selected;
                        } else {
                            self.details = Some(e.path.clone());
                        }
                    }
                    if row.hovered() && idle {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    row.context_menu(|ui| {
                        if ui.button("Details").clicked() {
                            self.details = Some(e.path.clone());
                            ui.close_menu();
                        }
                        if ui.button("Copy full path").clicked() {
                            ui.ctx().copy_text(path.clone());
                            ui.close_menu();
                        }
                    });
                });
            }
        });
    }
    fn show_details(&mut self, ctx: &egui::Context) {
        let Some(path) = self.details.clone() else {
            return;
        };
        let Some(entry) = self.entries.iter().find(|e| e.path == path) else {
            self.details = None;
            return;
        };
        let (status, detail) = entry_status(entry, self.outcomes.get(&path));
        let mut open = true;
        egui::Window::new("Item details")
            .open(&mut open)
            .default_width(510.)
            .collapsible(false)
            .fade_in(false)
            .fade_out(false)
            .show(ctx, |ui| {
                ui.heading(entry.path.file_name().unwrap_or_default().to_string_lossy());
                ui.label(
                    egui::RichText::new(&status)
                        .strong()
                        .color(status_color(ui, &status)),
                );
                ui.label(detail);
                ui.separator();
                ui.strong("Full path");
                ui.label(entry.path.display().to_string());
                if ui.button("Copy full path").clicked() {
                    ctx.copy_text(entry.path.display().to_string());
                }
                ui.strong("Reason");
                if let Some(context) = &entry.proposal {
                    ui.label(format!("Proposal / {context}"));
                }
                ui.label(&entry.reason);
                ui.label(format!(
                    "{} · {}",
                    entry_kind(entry),
                    entry
                        .stamp
                        .as_ref()
                        .map(|s| size(s.bytes))
                        .unwrap_or_else(|| "Size unavailable".into())
                ));
            });
        if !open {
            self.details = None;
        }
    }
    fn show_review(&mut self, ctx: &egui::Context) {
        let Some(entries) = self.review.as_ref() else {
            return;
        };
        let mut cancel = false;
        let mut confirm = false;
        let manual = entries.iter().filter(|entry| !entry.recommended).count();
        let has_links = entries.iter().any(|e| {
            e.stamp
                .as_ref()
                .is_some_and(|s| s.descendants.iter().any(|n| n.links > 1))
        });
        let checks = usize::from(self.permanent) + usize::from(manual > 0);
        let list_height = (ctx.screen_rect().height()
            - 310.
            - checks as f32 * 36.
            - if has_links { 28. } else { 0. })
        .clamp(64., 310.);
        egui::Window::new("Review selected items")
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .collapsible(false)
            .resizable(false)
            .auto_sized()
            .frame(egui::Frame::window(&ctx.style()).inner_margin(12))
            .fade_in(false)
            .fade_out(false)
            .show(ctx, |ui| {
                ui.set_width(620.);
                let total = totals(entries).values().sum::<u64>();
                ui.horizontal(|ui| {
                    ui.heading(format!("{} {} selected", entries.len(), if entries.len() == 1 { "item" } else { "items" }));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(egui::RichText::new(size(total)).strong().size(18.))
                            .on_hover_text("Estimated logical size");
                    });
                });
                let accent = if self.permanent {ui.visuals().error_fg_color} else {success_color(ui)};
                let risk_fill = match (self.permanent, ui.visuals().dark_mode) {
                    (true, true) => egui::Color32::from_rgb(58, 32, 39),
                    (true, false) => egui::Color32::from_rgb(255, 238, 239),
                    (false, true) => egui::Color32::from_rgb(20, 47, 51),
                    (false, false) => egui::Color32::from_rgb(231, 245, 242),
                };
                egui::Frame::new().fill(risk_fill).stroke(egui::Stroke::new(1_f32, accent.gamma_multiply(0.6)))
                    .corner_radius(8).inner_margin(8).show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.label(egui::RichText::new(if self.permanent {"Permanent deletion"} else {"Recoverable cleanup"}).strong().color(accent));
                        ui.small(if self.permanent {
                            "Selected files will be permanently removed. This action cannot be undone."
                        } else {
                            "Retained files can be restored. Their disk space stays in use."
                        });
                    });
                ui.label(egui::RichText::new("Estimated logical size. Actual free space is measured after cleanup.").small().color(muted_color(ui)));
                ui.separator();
                // Only the item list scrolls. The risk summary, acknowledgements and actions stay visible.
                egui::ScrollArea::vertical().auto_shrink([false, true]).max_height(list_height)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 4.;
                        for (index, e) in entries.iter().enumerate() {
                            if index > 0 { ui.separator(); }
                            ui.horizontal_wrapped(|ui| {
                                ui.strong(e.path.file_name().unwrap_or_default().to_string_lossy());
                                if let Some(stamp) = &e.stamp {
                                    ui.label(egui::RichText::new(size(stamp.bytes)).small().color(muted_color(ui)));
                                }
                            });
                            ui.add(egui::Label::new(egui::RichText::new(e.path.display().to_string()).small().color(muted_color(ui))).wrap());
                            ui.horizontal_wrapped(|ui| {
                                let assessment = if e.recommended { "Recognized cache" } else { "Manual review" };
                                ui.label(egui::RichText::new(assessment).small().strong().color(if e.recommended {success_color(ui)} else {ui.visuals().text_color()}));
                                let reason = e.reason.split_once(" | ").map_or(e.reason.as_str(), |(_, reason)| reason);
                                ui.add(egui::Label::new(egui::RichText::new(reason).small().color(muted_color(ui))).wrap());
                            });
                        }
                    });
                if has_links {
                    ui.small("All hard link names are inside their selected folder. Shared file data is counted once.");
                }
                if checks > 0 {
                    ui.separator();
                    egui::Frame::new().fill(ui.visuals().faint_bg_color).corner_radius(6).inner_margin(8).show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        if self.permanent {
                            ui.horizontal(|ui| { ui.add(egui::Checkbox::new(&mut self.acknowledge, "I understand these items will be permanently deleted.")); });
                        }
                        if manual > 0 {
                            let label = if manual == 1 {"I have reviewed this manually selected item.".into()} else {format!("I have reviewed all {manual} manually selected items.")};
                            ui.horizontal(|ui| {ui.add(egui::Checkbox::new(&mut self.acknowledge_manual, label));});
                        }
                    });
                }
                ui.separator();
                ui.horizontal(|ui| {
                    let enabled = (!self.permanent || self.acknowledge) && (manual == 0 || self.acknowledge_manual);
                    let mut action = primary_button("Confirm Delete", enabled);
                    if self.permanent && enabled {
                        action = action.fill(egui::Color32::from_rgb(171, 55, 51));
                    }
                    if !enabled {ui.label(egui::RichText::new("Complete the required confirmations.").small().color(muted_color(ui))); }
                    let gap=(ui.available_width()-235.).max(0.);ui.add_space(gap);
                    cancel = ui.add_sized([88., 34.], egui::Button::new("Cancel").corner_radius(6)).clicked();
                    confirm = ui.add_enabled(enabled, action).clicked();
                });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) || cancel {
            self.review = None;
        } else if confirm {
            let entries = self.review.take().unwrap();
            self.begin(entries);
        }
    }
}
impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.render(ctx);
        #[cfg(not(feature = "store"))]
        self.updater.acknowledge(ctx);
    }
}
impl App {
    fn render(&mut self, ctx: &egui::Context) {
        let was_loading = self.rx.is_some();
        self.poll();
        if was_loading && self.rx.is_none() && !self.manifests.is_empty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
                "AgentCleanup | Proposal | {} item{}",
                self.entries.len(),
                if self.entries.len() == 1 { "" } else { "s" }
            )));
        }
        let idle = self.rx.is_none() && self.review.is_none() && self.restore_review.is_none();
        #[cfg(not(feature = "store"))]
        let idle = idle && !self.updater.poll_and_show(ctx, &mut self.status, idle);
        if self.rx.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        self.show_toolbar(ctx, idle);
        if !self.entries.is_empty() || self.running_delete {
            self.show_footer(ctx, idle);
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::central_panel(&ctx.style()).inner_margin(10))
            .show(ctx, |ui| {
                if let Some(summary) = &self.summary {
                    show_summary(ui, summary, &mut self.report_open);
                    ui.add_space(7.);
                }
                self.show_handoff(ui, idle);
                self.show_table(ui, idle);
            });
        if self.report_open {
            let mut restore = None;
            let mut open = self.report_open;
            egui::Window::new("Last operation report")
                .open(&mut open)
                .collapsible(false)
                .default_width(700.)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .default_height((ctx.screen_rect().height() * 0.62).clamp(240., 430.))
                .fade_in(false)
                .fade_out(false)
                .show(ctx, |ui| {
                    let summary = OperationReport::parse(&self.report);
                    ui.horizontal_wrapped(|ui| {
                        let (deleted, failed, skipped) = summary.counts();
                        let retained = summary
                            .items
                            .values()
                            .filter(|o| matches!(o, ItemOutcome::Retained(_)))
                            .count();
                        ui.strong(format!("{deleted} deleted  /  {retained} retained"));
                        if failed > 0 {
                            ui.colored_label(
                                ui.visuals().error_fg_color,
                                format!("{failed} errors"),
                            );
                        }
                        if skipped > 0 {
                            ui.label(format!("{skipped} skipped"));
                        }
                        if ui.button("Copy report").clicked() {
                            ctx.copy_text(self.report.join("\n"));
                        }
                    });
                    if let Some(delta) = summary.net_change() {
                        ui.small(format!(
                            "Measured change: {}{}",
                            if delta < 0 { "−" } else { "+" },
                            size(delta.unsigned_abs().min(u64::MAX as u128) as u64)
                        ));
                    }
                    for (drive, before) in &summary.before {
                        let after = summary.after.get(drive).copied().flatten();
                        ui.small(format!(
                            "{drive} free space   {}  →  {}",
                            before.map(size).unwrap_or_else(|| "Unavailable".into()),
                            after.map(size).unwrap_or_else(|| "Unavailable".into())
                        ));
                    }
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, true])
                        .max_height((ctx.screen_rect().height() * 0.55).max(120.))
                        .show(ui, |ui| {
                            for (path, outcome) in &summary.items {
                                let (label, recovery, message) = match outcome {
                                    ItemOutcome::Deleted => ("Deleted", None, None),
                                    ItemOutcome::Retained(path) => {
                                        ("Retained", Some(path.clone()), None)
                                    }
                                    ItemOutcome::Failed(error) => (
                                        "Error",
                                        error
                                            .rsplit_once("; recovery location: ")
                                            .map(|(_, location)| PathBuf::from(location)),
                                        Some(error.as_str()),
                                    ),
                                    ItemOutcome::Skipped(error) => {
                                        ("Skipped", None, Some(error.as_str()))
                                    }
                                };
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.set_max_width((ui.available_width() - 155.).max(140.));
                                        ui.horizontal_wrapped(|ui| {
                                            ui.strong(
                                                path.file_name()
                                                    .unwrap_or_default()
                                                    .to_string_lossy(),
                                            );
                                            ui.colored_label(status_color(ui, label), label);
                                        });
                                        ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(path.display().to_string())
                                                    .small()
                                                    .color(muted_color(ui)),
                                            )
                                            .wrap(),
                                        );
                                    });
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if let Some(recovery) = &recovery {
                                                if recovery.exists() {
                                                    if ui
                                                        .add_enabled(
                                                            idle,
                                                            egui::Button::new(
                                                                "Restore retained item",
                                                            ),
                                                        )
                                                        .clicked()
                                                    {
                                                        restore = Some(recovery.clone());
                                                    }
                                                } else {
                                                    ui.small("Recovery unavailable");
                                                }
                                            }
                                        },
                                    );
                                });
                                if let Some(message) = message {
                                    ui.add(egui::Label::new(message).wrap());
                                }
                                if let Some(recovery) = recovery {
                                    ui.collapsing("Recovery location", |ui| {
                                        ui.label(recovery.display().to_string());
                                    });
                                }
                                ui.separator();
                            }
                            if summary.items.is_empty() {
                                ui.label("No item results recorded.");
                            }
                        });
                });
            self.report_open = open;
            if let Some(path) = restore {
                self.report_open = false;
                self.prepare_restore(path);
            }
        }
        self.show_details(ctx);
        self.show_review(ctx);
        if let Some(review) = &self.restore_review {
            let mut confirm = false;
            let mut cancel = false;
            egui::Window::new("Review restore")
                .auto_sized()
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .collapsible(false)
                .resizable(false)
                .fade_in(false)
                .fade_out(false)
                .show(ctx, |ui| {
                    ui.set_width(620.);
                    ui.heading(format!("{} objects to restore", review.nodes.len()));
                    egui::Frame::new().fill(ui.visuals().faint_bg_color).corner_radius(8).inner_margin(10).show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.colored_label(success_color(ui), "Original destination");
                        ui.add(egui::Label::new(review.destination.display().to_string()).wrap());
                        if ui.small_button("Copy destination").clicked() {ctx.copy_text(review.destination.display().to_string());}
                    });
                    ui.collapsing("Recovery source", |ui| {
                        ui.add(egui::Label::new(review.source.display().to_string()).wrap());
                    });
                    ui.label("Existing files will never be overwritten.");
                    if !review.existing.is_empty() { ui.label(format!("Merge into {} existing reviewed folders; existing files stay untouched.", review.existing.len())); }
                    ui.separator();
                    ui.strong("Contents to restore");
                    egui::ScrollArea::vertical().auto_shrink([false,true])
                        .max_height((ctx.screen_rect().height()-300.).clamp(60.,220.))
                        .show(ui, |ui| {
                            for node in &review.nodes {
                                let relative = node.path.strip_prefix(&review.source).unwrap_or(&node.path);
                                let label = if relative.as_os_str().is_empty() {review.source.file_name().unwrap_or_default().to_string_lossy().into_owned()} else {relative.display().to_string()};
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(label).on_hover_text(node.path.display().to_string());
                                    ui.small(if node.directory {"Folder".into()} else {size(node.bytes)});
                                });
                            }
                        });
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.add_space((ui.available_width() - 210.).max(0.));
                        cancel = ui.button("Cancel").clicked();
                        confirm = ui.add(primary_button("Confirm restore", true)).clicked();
                    });
                });
            if confirm {
                if let Some(review) = self.restore_review.take() {
                    self.begin_restore(review);
                }
            } else if cancel || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.restore_review = None;
            }
        }
    }
}
fn main() -> eframe::Result {
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    #[cfg(not(feature = "store"))]
    let health = first.as_deref().is_some_and(|arg| arg == "--update-health");
    #[cfg(not(feature = "store"))]
    let marker = if health {
        args.next().map(PathBuf::from)
    } else {
        None
    };
    #[cfg(not(feature = "store"))]
    let first = if health { None } else { first };
    let restore = first
        .as_deref()
        .is_some_and(|arg| arg == "--review-restore");
    let proposal = if restore { args.next() } else { first }.map(PathBuf::from);
    #[cfg(not(feature = "store"))]
    let mut graphics = eframe::egui_wgpu::WgpuConfiguration::default();
    #[cfg(not(feature = "store"))]
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut graphics.wgpu_setup {
        setup.instance_descriptor.backends = wgpu::Backends::DX12;
    }
    eframe::run_native(
        "AgentCleanup",
        eframe::NativeOptions {
            renderer: eframe::Renderer::Wgpu,
            #[cfg(not(feature = "store"))]
            wgpu_options: graphics,
            viewport: egui::ViewportBuilder::default()
                .with_icon(
                    eframe::icon_data::from_png_bytes(include_bytes!(
                        "../assets/AgentCleanup-icon.png"
                    ))
                    .expect("Embedded AgentCleanup icon"),
                )
                .with_inner_size([1190., 630.])
                .with_min_inner_size([820., 480.]),
            ..Default::default()
        },
        Box::new(move |cc| {
            install_fonts(&cc.egui_ctx);
            theme(&cc.egui_ctx, true);
            let mut app = App::default();
            #[cfg(not(feature = "store"))]
            {
                app.updater.health = marker;
                if proposal.is_none() && !health {
                    app.updater.check(true);
                }
            }
            if let Some(path) = proposal {
                if restore {
                    app.prepare_restore(path);
                } else if path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
                {
                    app.load(path, true);
                } else {
                    app.status = "Choose a version-1 JSON proposal.".into();
                }
            } else {
                let _ = storage::prune_proposals();
            }
            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod selection_tests {
    use super::*;
    #[test]
    fn layout_keeps_primary_controls_visible_in_both_themes() {
        for dark in [true, false] {
            for (width, height) in [(820., 480.), (1190., 630.)] {
                let ctx = egui::Context::default();
                theme(&ctx, dark);
                let mut app = App::default();
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, height));
                let render = |app: &mut App| {
                    ctx.run(
                        egui::RawInput {
                            screen_rect: Some(screen),
                            ..Default::default()
                        },
                        |ctx| app.render(ctx),
                    )
                };
                let check = |output: &egui::FullOutput, label: &str| {
                    let (clip, rect) = output
                        .shapes
                        .iter()
                        .find_map(|shape| {
                            if let egui::Shape::Text(text) = &shape.shape {
                                if text.galley.text() == label {
                                    return Some((shape.clip_rect, text.visual_bounding_rect()));
                                }
                            }
                            None
                        })
                        .unwrap_or_else(|| panic!("Missing {label} at {width}, dark={dark}"));
                    assert!(
                        screen.expand(1.).contains_rect(rect)
                            && clip.expand(1.).contains_rect(rect),
                        "Clipped {label}: {rect:?} at {width}, dark={dark}"
                    );
                    rect
                };
                let _ = render(&mut app);
                let output = render(&mut app);
                let theme_button = check(&output, if dark { "Light theme" } else { "Dark theme" });
                assert!(
                    theme_button.right() > width - 35.,
                    "Theme control is not right aligned"
                );
                for label in [
                    "Copy prompt for my coding agent",
                    "Choose workspace",
                    "More actions",
                    "Restore from recovery",
                ] {
                    check(&output, label);
                }
                app.entries.push(entry("generated-cache", false));
                app.roots.push(PathBuf::from("D:/fixture"));
                let _ = render(&mut app);
                let output = render(&mut app);
                let theme_button = check(&output, if dark { "Light theme" } else { "Dark theme" });
                assert!(
                    theme_button.right() > width - 35.,
                    "Loaded toolbar is not right aligned"
                );
                for label in [
                    "Copy prompt for my coding agent",
                    "Choose workspace",
                    "More actions",
                    "Select All",
                    "Filters",
                    "File / folder",
                    "Status",
                    "Actions",
                    "Review selected",
                    "Recoverable",
                    "Permanent",
                ] {
                    check(&output, label);
                }
            }
        }
    }
    #[test]
    fn permanent_review_keeps_acknowledgments_and_actions_visible() {
        for dark in [true, false] {
            let ctx = egui::Context::default();
            theme(&ctx, dark);
            let mut app = App::default();
            app.permanent = true;
            app.review = Some(
                (0..6)
                    .map(|i| {
                        let mut e = entry(&format!("disposable-long-path-file-{i}.png"), false);
                        e.recommended = false;
                        e
                    })
                    .collect(),
            );
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(820., 480.));
            let render = |app: &mut App, events: Vec<egui::Event>| {
                ctx.run(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        events,
                        ..Default::default()
                    },
                    |ctx| app.render(ctx),
                )
            };
            let position = |app: &mut App, label: &str| {
                render(app, vec![]);
                let output = render(app, vec![]);
                let (clip, rect) = output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(t) if t.galley.text() == label => {
                            Some((shape.clip_rect, t.visual_bounding_rect()))
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("Missing {label}, dark={dark}"));
                assert!(
                    screen.expand(1.).contains_rect(rect) && clip.expand(1.).contains_rect(rect),
                    "Clipped {label}, dark={dark}, rect={rect:?}, clip={clip:?}"
                );
                rect.center()
            };
            let click = |app: &mut App, label: &str| {
                let pos = position(app, label);
                for pressed in [true, false] {
                    render(
                        app,
                        vec![
                            egui::Event::PointerMoved(pos),
                            egui::Event::PointerButton {
                                pos,
                                button: egui::PointerButton::Primary,
                                pressed,
                                modifiers: Default::default(),
                            },
                        ],
                    );
                }
            };
            click(&mut app, "Confirm Delete");
            assert!(app.review.is_some() && app.rx.is_none());
            click(
                &mut app,
                "I understand these items will be permanently deleted.",
            );
            assert!(app.acknowledge && !app.acknowledge_manual);
            click(&mut app, "Confirm Delete");
            assert!(app.review.is_some() && app.rx.is_none());
            click(&mut app, "I have reviewed all 6 manually selected items.");
            assert!(app.acknowledge && app.acknowledge_manual);
            click(&mut app, "Cancel");
            assert!(app.review.is_none() && app.rx.is_none());
        }
    }
    fn entry(name: &str, blocked: bool) -> Entry {
        Entry {
            workspace: PathBuf::from("D:\\fixture"),
            path: PathBuf::from(format!("D:\\fixture\\{name}")),
            proposal: None,
            reason: String::new(),
            git: "Unknown".into(),
            stamp: None,
            error: blocked.then(|| "Protected".into()),
            recommended: !blocked,
            selected: false,
        }
    }
    fn load(app: &mut App, entries: Vec<Entry>) {
        let (tx, rx) = mpsc::channel();
        app.rx = Some(rx);
        tx.send(Message::Entries(Ok(entries))).unwrap();
        app.poll();
    }
    #[test]
    fn default_and_bulk_selection_preserve_protection() {
        let mut app = App::default();
        load(
            &mut app,
            vec![
                entry("a", false),
                entry("b", false),
                entry("protected", true),
            ],
        );
        assert!(all_selected(&app.entries));
        assert!(!app.entries[2].selected);
        toggle_all(&mut app.entries);
        assert!(app.entries.iter().all(|e| !e.selected));
        toggle_all(&mut app.entries);
        assert!(all_selected(&app.entries));
        assert!(!app.entries[2].selected);
        app.entries[0].selected = false;
        app.replace_on_load = true;
        load(
            &mut app,
            vec![
                entry("a", false),
                entry("b", false),
                entry("new", false),
                entry("protected", true),
            ],
        );
        assert!(
            !app.entries[0].selected
                && app.entries[1].selected
                && app.entries[2].selected
                && !app.entries[3].selected
        );
    }
    #[test]
    fn manual_data_is_never_preselected() {
        let mut app = App::default();
        let mut manual = entry("user-document", false);
        manual.recommended = false;
        manual.reason = "Trusted cache according to proposal".into();
        load(
            &mut app,
            vec![
                entry("verified-cache", false),
                manual.clone(),
                entry("protected", true),
            ],
        );
        assert!(app.entries[0].selected);
        assert!(!app.entries[1].selected && !app.entries[2].selected);
        toggle_all(&mut app.entries);
        assert!(app.entries[1].selected && !app.entries[2].selected);
        app.replace_on_load = true;
        load(&mut app, vec![entry("verified-cache", false), manual]);
        assert!(app.entries[1].selected);
        let mut no_longer_verified = entry("verified-cache", false);
        no_longer_verified.recommended = false;
        app.replace_on_load = true;
        load(&mut app, vec![no_longer_verified]);
        assert!(!app.entries[0].selected);
    }
    #[test]
    fn path_suffix_keeps_filename_and_unicode() {
        assert_eq!(
            tail_path(std::path::Path::new("D:\\long-path\\tiếng Việt"), 11),
            "…tiếng Việt"
        );
    }
    #[test]
    fn report_counts_real_delta_and_preserves_missing_evidence() {
        let lines = [
            "D: free before: Some(100)",
            "C: free before: Some(200)",
            "Success | D:\\fixture\\gone",
            "Access is denied | D:\\fixture\\failed",
            "Skipped: stopped | C:\\fixture\\skipped",
            "D: free after: Some(150)",
            "C: free after: Some(190)",
        ]
        .map(str::to_owned);
        let report = OperationReport::parse(&lines);
        assert_eq!(report.counts(), (1, 1, 1));
        assert_eq!(report.net_change(), Some(40));
        let mut missing = entry("gone", false);
        missing.path = std::env::current_dir()
            .unwrap()
            .join("nonexistent-summary-test-file");
        let mut existing = entry("present", false);
        existing.path = std::env::current_dir().unwrap();
        let summary = OperationReport {
            items: [
                (missing.path.clone(), ItemOutcome::Deleted),
                (existing.path.clone(), ItemOutcome::Deleted),
            ]
            .into(),
            ..Default::default()
        };
        let mut entries = vec![missing, existing];
        let mut results = BTreeMap::new();
        record_results(&mut entries, &mut results, &summary);
        assert_eq!(results.get(&entries[0].path), Some(&ItemOutcome::Deleted));
        assert!(!results.contains_key(&entries[1].path));
        assert!(entries[0].error.is_some());
        assert_eq!(summary.net_change(), None);
    }
    #[test]
    fn rescan_hides_confirmed_deleted_rows_but_keeps_report() {
        let root = std::env::current_dir().unwrap();
        let mut deleted = entry("deleted", true);
        deleted.path = root.join("rescan-confirmed-missing-test");
        let mut unknown = entry("unknown", true);
        unknown.path = root.join("rescan-unconfirmed-missing-test");
        let mut recreated = entry("recreated", false);
        recreated.path = root;
        let mut app = App::default();
        app.entries = vec![deleted.clone(), unknown.clone(), recreated.clone()];
        app.outcomes
            .insert(deleted.path.clone(), ItemOutcome::Deleted);
        app.outcomes
            .insert(recreated.path.clone(), ItemOutcome::Deleted);
        app.report = vec!["Previous report".into()];
        app.summary = Some(OperationReport {
            items: [
                (deleted.path.clone(), ItemOutcome::Deleted),
                (recreated.path.clone(), ItemOutcome::Deleted),
            ]
            .into(),
            before: [("D:".into(), Some(100))].into(),
            after: [("D:".into(), Some(200))].into(),
        });
        app.replace_on_load = true;
        load(
            &mut app,
            vec![deleted.clone(), unknown.clone(), recreated.clone()],
        );
        assert!(app.entries.iter().all(|e| e.path != deleted.path));
        assert!(app.entries.iter().any(|e| e.path == unknown.path));
        assert!(app.entries.iter().any(|e| e.path == recreated.path));
        assert!(!app.outcomes.contains_key(&recreated.path));
        assert_eq!(app.report, ["Previous report"]);
        assert_eq!(app.summary.as_ref().unwrap().counts(), (2, 0, 0));
        assert_eq!(app.summary.as_ref().unwrap().net_change(), Some(100));
        load(&mut app, vec![deleted, unknown, recreated]);
        assert_eq!(app.entries.len(), 2);
    }
}
