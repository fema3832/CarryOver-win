use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;

use anyhow::Result;
use chrono::Local;
use eframe::egui;

use crate::icons;
use crate::model::{
    format_bytes, AppEntry, AppSource, DebloatChoice, DriverMode, ExtensionChoice, FileChoice,
    LookSettings, PrivacyFlavor, ScanResult, StartupEntry, SystemChoice, TaskEntry, TweakSelection,
    APP_SAVE_LIMIT,
};
use crate::pkg_search::{self, PackageHit};
use crate::save::{
    self, LoadedSnapshot, SaveOutcome, SaveRequest, StartupFileRef, StartupSelection,
    SystemSelection,
};
use crate::scan;
use crate::util::CopyPlan;

enum Msg {
    Scan(Box<Result<ScanResult>>),
    Load(Box<Result<LoadedSnapshot>>),
    Save(Result<SaveOutcome>),
    Step(Result<Vec<String>>),
    Progress(f32, String),
    Tasks(Vec<TaskEntry>),
}

enum PackageMsg {
    Search(Result<Vec<PackageHit>>),
    Verify(Result<Option<PackageHit>>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConfirmAction {
    Scan,
    Load,
    Save,
    CheckShown,
    ClearShown,
    ClearPrograms,
    RemoveGames,
    DeleteDrivers,
}

#[derive(Clone)]
struct StartupConfig {
    entries: Vec<(StartupEntry, bool)>,
    files: Vec<(StartupFileRef, bool)>,
}

#[derive(Clone)]
struct TasksConfig {
    tasks: Vec<(TaskEntry, bool)>,
    saved: std::collections::HashSet<String>,
}

#[derive(Clone)]
struct UiState {
    apps: Vec<AppEntry>,
    screenshots: Vec<FileChoice>,
    files: Vec<FileChoice>,
    standard_folders: Vec<FileChoice>,
    extensions: Vec<ExtensionChoice>,
    bookmarks: Vec<FileChoice>,
    profiles: Vec<FileChoice>,
    look: LookSettings,
    look_checked: bool,
    hide_games: bool,
    shortcuts: bool,
    tweaks: TweakSelection,
    system: SystemChoice,
    startup_config: Option<StartupConfig>,
    tasks_config: Option<TasksConfig>,
    privacy: PrivacyFlavor,
    debloat: DebloatChoice,
    curated_remove_apps: bool,
    drivers: DriverMode,
    restore_files: bool,
    apps_mode: CopyPlan,
    files_mode: CopyPlan,
    screenshots_mode: CopyPlan,
    bookmarks_mode: CopyPlan,
    profiles_mode: CopyPlan,
    use_choco: bool,
    sequential_copy: bool,
}

fn task_key(task: &TaskEntry) -> String {
    format!("{}\\{}", task.path, task.name).to_lowercase()
}

fn standard_folders() -> Vec<FileChoice> {
    let home = crate::util::env_path("USERPROFILE");
    let candidates = [
        ("Desktop", crate::util::desktop_dir()),
        ("Documents", crate::util::documents_dir()),
        (
            "Downloads",
            home.as_ref().map(|path| path.join("Downloads")),
        ),
        ("Music", home.as_ref().map(|path| path.join("Music"))),
        ("Pictures", home.as_ref().map(|path| path.join("Pictures"))),
        ("Videos", home.as_ref().map(|path| path.join("Videos"))),
    ];
    let mut out = Vec::new();
    for (label, path) in candidates {
        let Some(path) = path else { continue };
        if !path.is_dir() {
            continue;
        }
        out.push(FileChoice {
            label: label.to_string(),
            bytes: 0,
            source: path,
            restore_to: None,
            checked: false,
            restore: true,
            app: None,
        });
    }
    out
}

fn selected_files(
    config: &[FileChoice],
    standard: &[FileChoice],
    restore: bool,
) -> Vec<FileChoice> {
    let mut out: Vec<FileChoice> = config
        .iter()
        .chain(standard)
        .filter(|choice| choice.checked)
        .cloned()
        .collect();
    out.sort_by_key(|choice| choice.source.components().count());
    let mut chosen: Vec<PathBuf> = Vec::new();
    out.retain(|choice| {
        if chosen.iter().any(|path| choice.source.starts_with(path)) {
            return false;
        }
        chosen.push(choice.source.clone());
        true
    });
    for choice in &mut out {
        choice.restore = restore;
    }
    out
}

fn same_folder(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    match (std::fs::canonicalize(left), std::fs::canonicalize(right)) {
        (Ok(a), Ok(b)) => a == b,
        _ => left
            .to_string_lossy()
            .eq_ignore_ascii_case(&right.to_string_lossy()),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConfigView {
    Startup,
    Tasks,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    Files,
    System,
    Privacy,
    Drivers,
    Steps,
}

impl ConfirmAction {
    fn question(self) -> &'static str {
        match self {
            Self::Scan => "Scan this PC and merge programs and folders into the list?",
            Self::Load => "Load the snapshot and replace the current list?",
            Self::Save => "Save the checked items into the snapshot folder?",
            Self::CheckShown => "Check every program that matches the filter?",
            Self::ClearShown => "Uncheck every program that matches the filter?",
            Self::ClearPrograms => "Remove the matching programs from the list?",
            Self::RemoveGames => "Remove the game installs from the list?",
            Self::DeleteDrivers => {
                "Delete the saved offline drivers from the snapshot? Use Online drivers instead."
            }
        }
    }
}

pub fn launch() -> Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 780.0])
            .with_icon(icons::window_icon()),
        ..Default::default()
    };
    eframe::run_native(
        "CarryOver",
        options,
        Box::new(|cc| {
            apply_dark_style(&cc.egui_ctx);
            Ok(Box::new(HelperApp::new()))
        }),
    )
    .map_err(|error| anyhow::anyhow!("{error}"))
}

fn apply_dark_style(ctx: &egui::Context) {
    let panel = egui::Color32::from_rgb(30, 33, 40);
    let window = egui::Color32::from_rgb(24, 26, 31);
    let field = egui::Color32::from_rgb(17, 19, 23);
    let surface = egui::Color32::from_rgb(42, 46, 56);
    let surface_hi = egui::Color32::from_rgb(54, 60, 72);
    let accent = egui::Color32::from_rgb(99, 102, 241);

    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = panel;
    visuals.window_fill = window;
    visuals.extreme_bg_color = field;
    visuals.faint_bg_color = surface;
    visuals.hyperlink_color = egui::Color32::from_rgb(129, 140, 248);
    visuals.selection.bg_fill = egui::Color32::from_rgba_unmultiplied(99, 102, 241, 110);
    visuals.selection.stroke = egui::Stroke::new(1.0_f32, egui::Color32::WHITE);
    visuals.window_rounding = egui::Rounding::same(10.0);
    visuals.menu_rounding = egui::Rounding::same(8.0);
    let corner = egui::Rounding::same(6.0);
    for widget in [
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        widget.rounding = corner;
    }
    visuals.widgets.noninteractive.bg_fill = panel;
    visuals.widgets.noninteractive.weak_bg_fill = panel;
    visuals.widgets.inactive.bg_fill = surface;
    visuals.widgets.inactive.weak_bg_fill = surface;
    visuals.widgets.hovered.bg_fill = surface_hi;
    visuals.widgets.hovered.weak_bg_fill = surface_hi;
    visuals.widgets.active.bg_fill = accent;
    visuals.widgets.active.weak_bg_fill = accent;
    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(8.0, 7.0);
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    style.spacing.interact_size.y = 26.0;
    style.spacing.window_margin = egui::Margin::same(10.0);
    style.spacing.menu_margin = egui::Margin::same(8.0);
    ctx.set_style(style);
}

struct HelperApp {
    snapshot_dir: String,
    filter: String,
    extra_folder: String,
    custom_scripts: Vec<PathBuf>,
    privacy: PrivacyFlavor,
    privacy_revert: bool,
    show_revert: bool,
    debloat: DebloatChoice,
    curated_remove_apps: bool,
    show_curated: bool,
    drivers: DriverMode,
    apps: Vec<AppEntry>,
    add_source: AppSource,
    add_query: String,
    add_results: Vec<PackageHit>,
    add_status: String,
    add_searching: bool,
    add_rx: Option<Receiver<PackageMsg>>,
    screenshots: Vec<FileChoice>,
    files: Vec<FileChoice>,
    config_filter: String,
    expanded_configs: HashSet<String>,
    standard_folders: Vec<FileChoice>,
    standard_sizes: Arc<Mutex<HashMap<PathBuf, u64>>>,
    extensions: Vec<ExtensionChoice>,
    bookmarks: Vec<FileChoice>,
    profiles: Vec<FileChoice>,
    look: LookSettings,
    look_checked: bool,
    hide_games: bool,
    shortcuts: bool,
    tweaks: TweakSelection,
    system: SystemChoice,
    startup_config: Option<StartupConfig>,
    tasks_config: Option<TasksConfig>,
    tasks_loading: bool,
    config_view: Option<ConfigView>,
    settings_tab: SettingsTab,
    restore_files: bool,
    show_log: bool,
    apps_mode: CopyPlan,
    files_mode: CopyPlan,
    screenshots_mode: CopyPlan,
    bookmarks_mode: CopyPlan,
    profiles_mode: CopyPlan,
    use_choco: bool,
    sequential_copy: bool,
    log: String,
    busy: Option<String>,
    progress: f32,
    confirm: Option<ConfirmAction>,
    rx: Option<Receiver<Msg>>,
    icons: HashMap<String, Option<egui::TextureHandle>>,
    undo_stack: Vec<UiState>,
    redo_stack: Vec<UiState>,
    last_state: Option<UiState>,
    last_hash: Option<u64>,
}

impl HelperApp {
    fn new() -> Self {
        let default_dir = crate::util::user_dir("carryover-snapshot")
            .map(|path| path.to_string_lossy().to_string())
            .unwrap_or_default();
        let standard_folders = standard_folders();
        let standard_sizes = Arc::new(Mutex::new(HashMap::new()));
        {
            let sizes = Arc::clone(&standard_sizes);
            let paths: Vec<PathBuf> = standard_folders
                .iter()
                .map(|choice| choice.source.clone())
                .collect();
            thread::spawn(move || {
                for path in paths {
                    let bytes = crate::util::dir_size(&path);
                    if let Ok(mut map) = sizes.lock() {
                        map.insert(path, bytes);
                    }
                }
            });
        }
        Self {
            snapshot_dir: default_dir,
            filter: String::new(),
            extra_folder: String::new(),
            custom_scripts: Vec::new(),
            privacy: PrivacyFlavor::default(),
            privacy_revert: false,
            show_revert: false,
            debloat: DebloatChoice::default(),
            curated_remove_apps: true,
            show_curated: false,
            drivers: DriverMode::default(),
            apps: Vec::new(),
            add_source: AppSource::Choco,
            add_query: String::new(),
            add_results: Vec::new(),
            add_status: String::new(),
            add_searching: false,
            add_rx: None,
            screenshots: Vec::new(),
            files: Vec::new(),
            config_filter: String::new(),
            expanded_configs: HashSet::new(),
            standard_folders,
            standard_sizes,
            extensions: Vec::new(),
            bookmarks: Vec::new(),
            profiles: Vec::new(),
            look: empty_look(),
            look_checked: false,
            hide_games: false,
            shortcuts: false,
            tweaks: TweakSelection::default(),
            system: SystemChoice::default(),
            startup_config: None,
            tasks_config: None,
            tasks_loading: false,
            config_view: None,
            settings_tab: SettingsTab::Files,
            restore_files: true,
            show_log: true,
            apps_mode: CopyPlan::Update,
            files_mode: CopyPlan::Update,
            screenshots_mode: CopyPlan::Update,
            bookmarks_mode: CopyPlan::Update,
            profiles_mode: CopyPlan::Update,
            use_choco: true,
            sequential_copy: false,
            log: "Scan this PC, check what should survive the reinstall, then Save.\n".to_string(),
            busy: None,
            progress: 0.0,
            confirm: None,
            rx: None,
            icons: HashMap::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            last_state: None,
            last_hash: None,
        }
    }

    fn pump(&mut self, _ctx: &egui::Context) {
        let Some(rx) = self.rx.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(Msg::Scan(result)) => {
                self.busy = None;
                self.icons.clear();
                match *result {
                    Ok(scan) => {
                        let previous = std::mem::take(&mut self.apps);
                        let had_programs = !previous.is_empty();
                        let (apps, added) = scan::merge_apps(&previous, scan.apps);
                        self.apps = apps;
                        self.files = merge_choices(std::mem::take(&mut self.files), scan.files);
                        self.screenshots =
                            merge_choices(std::mem::take(&mut self.screenshots), scan.screenshots);
                        self.normalize_config_groups();
                        self.extensions =
                            merge_extensions(std::mem::take(&mut self.extensions), scan.extensions);
                        self.bookmarks =
                            merge_choices(std::mem::take(&mut self.bookmarks), scan.bookmarks);
                        self.profiles = merge_choices(
                            std::mem::take(&mut self.profiles),
                            scan.browser_profiles,
                        );
                        self.look = scan.look;
                        for note in scan.notes {
                            self.log.push_str(&note);
                            self.log.push('\n');
                        }
                        self.log.push_str(&format!(
                            "Found {} programs, {} editor sets, {} browser items.\n",
                            self.apps.len(),
                            self.extensions.len(),
                            self.bookmarks.len()
                        ));
                        if had_programs && added > 0 {
                            self.log
                                .push_str(&format!("{added} programs were not in the list yet.\n"));
                        }
                    }
                    Err(error) => self.log.push_str(&format!("Scan failed: {error:#}\n")),
                }
            }
            Ok(Msg::Load(result)) => {
                self.busy = None;
                match *result {
                    Ok(loaded) => self.apply_loaded(loaded),
                    Err(error) => self.log.push_str(&format!("Load failed: {error:#}\n")),
                }
            }
            Ok(Msg::Save(result)) => {
                self.busy = None;
                match result {
                    Ok(outcome) => {
                        self.log.push_str("Snapshot saved.\n");
                        for note in outcome.notes {
                            self.log.push_str(&note);
                            self.log.push('\n');
                        }
                        self.log
                            .push_str("After Windows is back, run restore.cmd in that folder.\n");
                    }
                    Err(error) => self.log.push_str(&format!("Save failed: {error:#}\n")),
                }
            }
            Ok(Msg::Step(result)) => {
                self.busy = None;
                match result {
                    Ok(notes) => {
                        for note in notes {
                            self.log.push_str(&note);
                            self.log.push('\n');
                        }
                        self.log.push_str("Step finished.\n");
                    }
                    Err(error) => self.log.push_str(&format!("Step failed: {error:#}\n")),
                }
            }
            Ok(Msg::Progress(value, text)) => {
                self.progress = value.clamp(0.0, 1.0);
                let stamp = Local::now().format("%H:%M:%S");
                self.log.push_str(&format!("[{stamp}] {text}\n"));
                self.busy = Some(text);
                self.rx = Some(rx);
            }
            Ok(Msg::Tasks(discovered)) => {
                self.tasks_loading = false;
                self.apply_tasks_discovered(&discovered);
            }
            Err(TryRecvError::Empty) => self.rx = Some(rx),
            Err(TryRecvError::Disconnected) => self.busy = None,
        }
    }

    fn poll_package_search(&mut self) {
        let Some(rx) = self.add_rx.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(PackageMsg::Search(result)) => {
                self.add_searching = false;
                match result {
                    Ok(hits) => {
                        self.add_status = if hits.is_empty() {
                            "No matching package.".to_string()
                        } else {
                            format!("{} matches. Click Add to include one.", hits.len())
                        };
                        self.add_results = hits;
                    }
                    Err(error) => {
                        self.add_results.clear();
                        self.add_status = format!("Search failed: {error:#}");
                    }
                }
            }
            Ok(PackageMsg::Verify(result)) => {
                self.add_searching = false;
                match result {
                    Ok(Some(hit)) => self.add_package(hit),
                    Ok(None) => {
                        self.add_status =
                            "That package id was not found. Check the spelling.".to_string();
                    }
                    Err(error) => self.add_status = format!("Check failed: {error:#}"),
                }
            }
            Err(TryRecvError::Empty) => self.add_rx = Some(rx),
            Err(TryRecvError::Disconnected) => self.add_searching = false,
        }
    }

    fn start_package_search(&mut self) {
        if self.add_searching {
            return;
        }
        let query = self.add_query.trim().to_string();
        if query.is_empty() {
            self.add_status = "Type a package name or id first.".to_string();
            return;
        }
        let source = self.add_source;
        let (tx, rx) = mpsc::channel();
        self.add_rx = Some(rx);
        self.add_searching = true;
        self.add_results.clear();
        self.add_status = format!("Searching {}...", source.label());
        thread::spawn(move || {
            let _ = tx.send(PackageMsg::Search(pkg_search::search(source, &query)));
        });
    }

    fn start_package_verify(&mut self) {
        if self.add_searching {
            return;
        }
        let id = self.add_query.trim().to_string();
        if id.is_empty() {
            self.add_status = "Type the exact package id first.".to_string();
            return;
        }
        let source = self.add_source;
        let (tx, rx) = mpsc::channel();
        self.add_rx = Some(rx);
        self.add_searching = true;
        self.add_results.clear();
        self.add_status = format!("Checking {} {}...", source.label(), id);
        thread::spawn(move || {
            let _ = tx.send(PackageMsg::Verify(pkg_search::verify(source, &id)));
        });
    }

    fn add_package(&mut self, hit: PackageHit) {
        if let Some(existing) = self
            .apps
            .iter_mut()
            .find(|app| app.source == hit.source && app.id.eq_ignore_ascii_case(&hit.id))
        {
            existing.checked = true;
            self.add_status = format!(
                "{} {} is already in the list; it is checked now.",
                hit.source.label(),
                hit.id
            );
            return;
        }
        let note = if hit.source == AppSource::Choco && !self.use_choco {
            "added by hand, but Chocolatey is off".to_string()
        } else {
            "added by hand".to_string()
        };
        self.add_status = format!("Added {} {}.", hit.source.label(), hit.id);
        self.apps.push(AppEntry {
            name: hit.name,
            source: hit.source,
            id: hit.id,
            version: hit.version,
            checked: true,
            note: Some(note),
            icon: None,
            game: false,
            app_files: None,
            payload_bytes: 0,
        });
        self.apps.sort_by_key(|app| app.name.to_lowercase());
    }

    fn add_package_ui(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        ui.horizontal(|ui| {
            ui.strong("Add a package by hand");
            let choco = ui.radio_value(&mut self.add_source, AppSource::Choco, "Chocolatey");
            let winget = ui.radio_value(&mut self.add_source, AppSource::Winget, "winget");
            if choco.changed() || winget.changed() {
                self.add_results.clear();
                self.add_status.clear();
            }
        });
        let mut search = false;
        let mut verify = false;
        ui.horizontal(|ui| {
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.add_query)
                    .hint_text("name or package id")
                    .desired_width(320.0),
            );
            if ui
                .add_enabled(!self.add_searching, egui::Button::new("Search"))
                .clicked()
            {
                search = true;
            }
            if hint(
                ui.add_enabled(!self.add_searching, egui::Button::new("Add exact id")),
                "Checks that the package exists, then adds it to the list.",
            )
            .clicked()
            {
                verify = true;
            }
            if response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                search = true;
            }
            if self.add_searching {
                ui.spinner();
            }
        });
        if self.add_source == AppSource::Choco && !self.use_choco {
            ui.colored_label(
                egui::Color32::from_rgb(230, 180, 90),
                "Chocolatey is off for this snapshot. Turn on \"Use Chocolatey\", or this package is skipped on restore.",
            );
        }
        if !self.add_status.is_empty() {
            ui.label(&self.add_status);
        }
        let mut add: Option<PackageHit> = None;
        if !self.add_results.is_empty() {
            egui::ScrollArea::vertical()
                .max_height(150.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for hit in &self.add_results {
                        ui.horizontal(|ui| {
                            if let Some(version) = &hit.version {
                                ui.label(format!("{}  [{}]  {version}", hit.name, hit.id));
                            } else {
                                ui.label(format!("{}  [{}]", hit.name, hit.id));
                            }
                            if ui.small_button("Add").clicked() {
                                add = Some(hit.clone());
                            }
                        });
                    }
                });
        }
        if search {
            self.start_package_search();
        }
        if verify {
            self.start_package_verify();
        }
        if let Some(hit) = add {
            self.add_package(hit);
        }
        ui.separator();
    }

    fn start_scan(&mut self) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some("Scanning this PC".to_string());
        self.progress = 0.0;
        self.log
            .push_str("Scanning installed programs and config folders.\n");
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let use_choco = self.use_choco;
        thread::spawn(move || {
            let progress_tx = tx.clone();
            let progress = move |value: f32, text: &str| {
                let _ = progress_tx.send(Msg::Progress(value, text.to_string()));
            };
            let result = scan::scan_with(&progress, use_choco);
            let _ = tx.send(Msg::Scan(Box::new(result)));
        });
    }

    fn start_load(&mut self) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some("Loading snapshot".to_string());
        self.progress = 0.15;
        let dir = PathBuf::from(self.snapshot_dir.trim());
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        thread::spawn(move || {
            let _ = tx.send(Msg::Progress(0.2, "Reading manifest".to_string()));
            let loaded = save::load(&dir).map(|mut loaded| {
                scan::attach_icons(&mut loaded.apps);
                loaded
            });
            let _ = tx.send(Msg::Load(Box::new(loaded)));
        });
    }

    fn apply_loaded(&mut self, loaded: LoadedSnapshot) {
        let programs = loaded.apps.len();
        let dir = self.snapshot_dir.trim().to_string();
        self.apps = loaded.apps;
        self.files = loaded.files;
        self.screenshots = loaded.screenshots;
        self.standard_folders = standard_folders();
        self.restore_files = true;
        self.apps_mode = CopyPlan::Keep;
        self.files_mode = CopyPlan::Keep;
        self.screenshots_mode = CopyPlan::Keep;
        self.bookmarks_mode = CopyPlan::Keep;
        self.profiles_mode = CopyPlan::Keep;
        let mut index = 0;
        while index < self.files.len() {
            let source = self.files[index].source.clone();
            let matched = self
                .standard_folders
                .iter_mut()
                .find(|standard| same_folder(&standard.source, &source));
            if let Some(standard) = matched {
                standard.checked = true;
                self.files.remove(index);
            } else {
                index += 1;
            }
        }
        self.normalize_config_groups();
        self.custom_scripts = save::snapshot_scripts(Path::new(self.snapshot_dir.trim()));
        self.extensions = loaded.extensions;
        self.bookmarks = loaded.bookmarks;
        self.profiles = loaded.profiles;
        self.shortcuts = loaded.shortcuts;
        self.tweaks = loaded.tweaks;
        self.system = loaded.system;
        self.privacy = loaded.privacy;
        self.privacy_revert = loaded.privacy_revert;
        self.debloat = loaded.debloat;
        self.drivers = loaded.drivers;
        self.use_choco = loaded.use_choco;
        self.startup_config = None;
        self.tasks_config = None;
        self.tasks_loading = false;
        self.config_view = None;
        if let Some(look) = loaded.look {
            self.look = look;
            self.look_checked = true;
        } else {
            self.look_checked = false;
        }
        self.icons.clear();
        let checked = self.apps.iter().filter(|app| app.checked).count();
        for note in loaded.notes {
            self.log.push_str(&note);
            self.log.push('\n');
        }
        self.log.push_str(&format!(
            "Loaded {programs} programs from {dir}. {checked} are checked.\n"
        ));
        self.log
            .push_str("Scan adds programs from this PC that are not in the snapshot yet.\n");
    }

    fn add_folder_path(&mut self, path: PathBuf) {
        if !path.is_dir() {
            self.log.push_str("That folder does not exist.\n");
            return;
        }
        let label = path.display().to_string();
        if self.files.iter().any(|choice| choice.source == path) {
            self.log
                .push_str(&format!("{label} is already in the list.\n"));
            return;
        }
        let bytes = crate::util::dir_size(&path);
        self.log.push_str(&format!(
            "Added folder {label}. It is saved on the next Save.\n"
        ));
        self.files.push(FileChoice {
            label,
            source: path,
            restore_to: None,
            bytes,
            checked: true,
            restore: true,
            app: None,
        });
        self.extra_folder.clear();
    }

    fn capture_state(&self) -> UiState {
        UiState {
            apps: self.apps.clone(),
            screenshots: self.screenshots.clone(),
            files: self.files.clone(),
            standard_folders: self.standard_folders.clone(),
            extensions: self.extensions.clone(),
            bookmarks: self.bookmarks.clone(),
            profiles: self.profiles.clone(),
            look: self.look.clone(),
            look_checked: self.look_checked,
            hide_games: self.hide_games,
            shortcuts: self.shortcuts,
            tweaks: self.tweaks,
            system: self.system,
            startup_config: self.startup_config.clone(),
            tasks_config: self.tasks_config.clone(),
            privacy: self.privacy,
            debloat: self.debloat,
            curated_remove_apps: self.curated_remove_apps,
            drivers: self.drivers,
            restore_files: self.restore_files,
            apps_mode: self.apps_mode,
            files_mode: self.files_mode,
            screenshots_mode: self.screenshots_mode,
            bookmarks_mode: self.bookmarks_mode,
            profiles_mode: self.profiles_mode,
            use_choco: self.use_choco,
            sequential_copy: self.sequential_copy,
        }
    }

    fn apply_state(&mut self, state: UiState) {
        self.apps = state.apps;
        self.screenshots = state.screenshots;
        self.files = state.files;
        self.standard_folders = state.standard_folders;
        self.extensions = state.extensions;
        self.bookmarks = state.bookmarks;
        self.profiles = state.profiles;
        self.look = state.look;
        self.look_checked = state.look_checked;
        self.hide_games = state.hide_games;
        self.shortcuts = state.shortcuts;
        self.tweaks = state.tweaks;
        self.system = state.system;
        self.startup_config = state.startup_config;
        self.tasks_config = state.tasks_config;
        self.privacy = state.privacy;
        self.debloat = state.debloat;
        self.curated_remove_apps = state.curated_remove_apps;
        self.drivers = state.drivers;
        self.restore_files = state.restore_files;
        self.apps_mode = state.apps_mode;
        self.files_mode = state.files_mode;
        self.screenshots_mode = state.screenshots_mode;
        self.bookmarks_mode = state.bookmarks_mode;
        self.profiles_mode = state.profiles_mode;
        self.use_choco = state.use_choco;
        self.sequential_copy = state.sequential_copy;
    }

    fn state_hash(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        for app in &self.apps {
            app.id.hash(&mut hasher);
            app.checked.hash(&mut hasher);
        }
        for choice in &self.files {
            choice.source.hash(&mut hasher);
            choice.checked.hash(&mut hasher);
        }
        for choice in &self.screenshots {
            choice.source.hash(&mut hasher);
            choice.checked.hash(&mut hasher);
        }
        for choice in &self.standard_folders {
            choice.source.hash(&mut hasher);
            choice.checked.hash(&mut hasher);
        }
        for set in &self.extensions {
            set.editor.hash(&mut hasher);
            set.label.hash(&mut hasher);
            set.checked.hash(&mut hasher);
        }
        for choice in &self.bookmarks {
            choice.source.hash(&mut hasher);
            choice.checked.hash(&mut hasher);
        }
        for choice in &self.profiles {
            choice.source.hash(&mut hasher);
            choice.checked.hash(&mut hasher);
        }
        self.look_checked.hash(&mut hasher);
        self.hide_games.hash(&mut hasher);
        self.shortcuts.hash(&mut hasher);
        self.tweaks.ai.hash(&mut hasher);
        self.tweaks.privacy.hash(&mut hasher);
        self.tweaks.system.hash(&mut hasher);
        self.tweaks.onedrive.hash(&mut hasher);
        self.system.startup.hash(&mut hasher);
        self.system.scheduled_tasks.hash(&mut hasher);
        self.system.taskbar.hash(&mut hasher);
        std::mem::discriminant(&self.privacy).hash(&mut hasher);
        std::mem::discriminant(&self.debloat).hash(&mut hasher);
        std::mem::discriminant(&self.drivers).hash(&mut hasher);
        self.curated_remove_apps.hash(&mut hasher);
        self.restore_files.hash(&mut hasher);
        std::mem::discriminant(&self.apps_mode).hash(&mut hasher);
        std::mem::discriminant(&self.files_mode).hash(&mut hasher);
        std::mem::discriminant(&self.screenshots_mode).hash(&mut hasher);
        std::mem::discriminant(&self.bookmarks_mode).hash(&mut hasher);
        std::mem::discriminant(&self.profiles_mode).hash(&mut hasher);
        self.use_choco.hash(&mut hasher);
        self.sequential_copy.hash(&mut hasher);
        if let Some(config) = &self.startup_config {
            for (entry, checked) in &config.entries {
                entry.name.hash(&mut hasher);
                checked.hash(&mut hasher);
            }
            for (file, checked) in &config.files {
                file.source.hash(&mut hasher);
                checked.hash(&mut hasher);
            }
        }
        if let Some(config) = &self.tasks_config {
            for (task, checked) in &config.tasks {
                task.path.hash(&mut hasher);
                task.name.hash(&mut hasher);
                checked.hash(&mut hasher);
            }
        }
        hasher.finish()
    }

    fn track_undo(&mut self) {
        let hash = self.state_hash();
        match self.last_hash {
            None => {
                self.last_state = Some(self.capture_state());
                self.last_hash = Some(hash);
            }
            Some(previous) if previous == hash => {}
            Some(_) => {
                if let Some(state) = self.last_state.take() {
                    self.undo_stack.push(state);
                    if self.undo_stack.len() > 20 {
                        self.undo_stack.remove(0);
                    }
                }
                self.redo_stack.clear();
                self.last_state = Some(self.capture_state());
                self.last_hash = Some(hash);
            }
        }
    }

    fn undo(&mut self) {
        let Some(previous) = self.undo_stack.pop() else {
            return;
        };
        let current = self.capture_state();
        self.redo_stack.push(current);
        self.apply_state(previous);
        self.last_state = Some(self.capture_state());
        self.last_hash = Some(self.state_hash());
        self.log.push_str("Undo.\n");
    }

    fn redo(&mut self) {
        let Some(next) = self.redo_stack.pop() else {
            return;
        };
        let current = self.capture_state();
        self.undo_stack.push(current);
        self.apply_state(next);
        self.last_state = Some(self.capture_state());
        self.last_hash = Some(self.state_hash());
        self.log.push_str("Redo.\n");
    }

    fn normalize_config_groups(&mut self) {
        let mut checked_by_app: HashMap<String, bool> = HashMap::new();
        for choice in &self.files {
            if let Some(app) = &choice.app {
                let entry = checked_by_app.entry(app.clone()).or_insert(false);
                *entry |= choice.checked;
            }
        }
        for choice in &mut self.files {
            if let Some(app) = &choice.app {
                if let Some(checked) = checked_by_app.get(app) {
                    choice.checked = *checked;
                }
            }
        }
    }

    fn saved_bytes_estimate(&self) -> u64 {
        let mut bytes: u64 = 0;
        for app in &self.apps {
            if app.checked && app.source == AppSource::Exe {
                bytes += app.payload_bytes;
            }
        }
        for choice in self
            .files
            .iter()
            .chain(self.standard_folders.iter())
            .chain(self.screenshots.iter())
        {
            if choice.checked {
                bytes += choice.bytes;
            }
        }
        for choice in &self.bookmarks {
            if choice.checked {
                bytes += choice.bytes;
            }
        }
        for choice in &self.profiles {
            if choice.checked {
                bytes += choice.bytes;
            }
        }
        bytes
    }

    fn estimate_label(&self) -> String {
        let bytes = self.saved_bytes_estimate();
        let minutes = bytes as f64 / (25.0 * 1_000_000.0) / 60.0;
        format!(
            "Estimated copy: {} (about {:.0} min at ~25 MB/s; slower on external or HDD targets)",
            format_bytes(bytes),
            minutes
        )
    }

    fn build_request(&self) -> SaveRequest {
        let startup_selection = self.startup_config.as_ref().map(|config| StartupSelection {
            entries: config
                .entries
                .iter()
                .filter(|(_, checked)| *checked)
                .map(|(item, _)| item.clone())
                .collect(),
            files: config
                .files
                .iter()
                .filter(|(_, checked)| *checked)
                .map(|(item, _)| item.clone())
                .collect(),
        });
        let tasks_selection = self.tasks_config.as_ref().map(|config| {
            config
                .tasks
                .iter()
                .filter(|(_, checked)| *checked)
                .map(|(item, _)| item.clone())
                .collect::<Vec<_>>()
        });
        let system_selection = if startup_selection.is_some() || tasks_selection.is_some() {
            Some(SystemSelection {
                startup: startup_selection,
                tasks: tasks_selection,
            })
        } else {
            None
        };
        SaveRequest {
            dir: PathBuf::from(&self.snapshot_dir),
            privacy: self.privacy,
            privacy_revert: self.privacy_revert,
            debloat: self.debloat,
            debloat_remove_apps: self.curated_remove_apps,
            drivers: self.drivers,
            scripts: self.custom_scripts.clone(),
            system_selection,
            apps: self.apps.clone(),
            files: selected_files(&self.files, &self.standard_folders, self.restore_files),
            screenshots: selected_files(&self.screenshots, &[], self.restore_files),
            extensions: self.extensions.clone(),
            look: self.look.clone(),
            look_checked: self.look_checked,
            bookmarks: self.bookmarks.clone(),
            profiles: self.profiles.clone(),
            shortcuts: self.shortcuts,
            tweaks: self.tweaks,
            system: self.system,
            apps_mode: self.apps_mode,
            files_mode: self.files_mode,
            screenshots_mode: self.screenshots_mode,
            bookmarks_mode: self.bookmarks_mode,
            profiles_mode: self.profiles_mode,
            use_choco: self.use_choco,
        }
    }

    fn start_step(&mut self, step: save::SaveStep) {
        if self.busy.is_some() {
            return;
        }
        crate::util::set_sequential_copy(self.sequential_copy);
        let label = format!("Running step: {}", step.label());
        self.busy = Some(label.clone());
        self.progress = 0.0;
        self.log.push_str(&format!("{label}\n"));
        let request = self.build_request();
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        thread::spawn(move || {
            let progress_tx = tx.clone();
            let progress = move |value: f32, text: &str| {
                let _ = progress_tx.send(Msg::Progress(value, text.to_string()));
            };
            let result = save::run_step(&request, step, &progress);
            let _ = tx.send(Msg::Step(result));
        });
    }

    fn start_save(&mut self) {
        if self.busy.is_some() {
            return;
        }
        crate::util::set_sequential_copy(self.sequential_copy);
        self.busy = Some("Saving snapshot".to_string());
        self.progress = 0.0;
        let request = self.build_request();
        self.log.push_str("Saving the checked items.\n");
        self.log.push_str(&format!(
            "Snapshot target: {}. External or network drives copy many small files slowly.\n",
            self.snapshot_dir
        ));
        let debug_apps = self.apps.iter().filter(|app| app.checked).count();
        let debug_files = self.files.iter().filter(|choice| choice.checked).count()
            + self
                .standard_folders
                .iter()
                .filter(|choice| choice.checked)
                .count();
        let debug_bookmarks = self
            .bookmarks
            .iter()
            .filter(|choice| choice.checked)
            .count();
        let debug_profiles = self.profiles.iter().filter(|choice| choice.checked).count();
        self.log.push_str(&format!(
            "[debug] {} programs, {} folders, {} bookmarks, {} profiles\n",
            debug_apps, debug_files, debug_bookmarks, debug_profiles
        ));
        self.log
            .push_str(&format!("[debug] {}\n", self.estimate_label()));
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        thread::spawn(move || {
            let progress_tx = tx.clone();
            let progress = move |value: f32, text: &str| {
                let _ = progress_tx.send(Msg::Progress(value, text.to_string()));
            };
            let result = save::save(&request, &progress);
            let _ = tx.send(Msg::Save(result));
        });
    }

    fn run_action(&mut self, action: ConfirmAction) {
        match action {
            ConfirmAction::Scan => self.start_scan(),
            ConfirmAction::Load => self.start_load(),
            ConfirmAction::Save => self.start_save(),
            ConfirmAction::DeleteDrivers => self.start_step(save::SaveStep::DeleteDrivers),
            ConfirmAction::CheckShown => set_shown(&mut self.apps, &self.filter, true),
            ConfirmAction::ClearShown => set_shown(&mut self.apps, &self.filter, false),
            ConfirmAction::ClearPrograms => {
                let before = self.apps.len();
                let filter = self.filter.clone();
                self.apps.retain(|app| !matches_filter(app, &filter));
                let removed = before - self.apps.len();
                self.log
                    .push_str(&format!("Removed {removed} programs from the list.\n"));
            }
            ConfirmAction::RemoveGames => {
                let count = scan::remove_game_exes(&mut self.apps);
                self.log
                    .push_str(&format!("Removed {count} games from the list.\n"));
            }
        }
    }

    fn toggle_games(&mut self) {
        if !self.hide_games {
            scan::mark_games(&mut self.apps);
        }
        self.hide_games = !self.hide_games;
        let count = self.apps.iter().filter(|app| app.game).count();
        let verb = if self.hide_games { "Hid" } else { "Showed" };
        self.log.push_str(&format!("{verb} {count} games.\n"));
    }

    fn confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(action) = self.confirm else {
            return;
        };
        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("confirm_backdrop"))
            .order(egui::Order::Middle)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (rect, _) =
                    ui.allocate_exact_size(screen.size(), egui::Sense::click_and_drag());
                ui.painter()
                    .rect_filled(rect, 0.0, egui::Color32::from_black_alpha(160));
            });
        let mut decision = None;
        egui::Window::new("Confirm")
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_min_width(360.0);
                ui.vertical_centered(|ui| {
                    ui.label(action.question());
                });
                if action == ConfirmAction::Save {
                    ui.add_space(6.0);
                    ui.vertical_centered(|ui| {
                        ui.label(self.estimate_label());
                    });
                }
                ui.add_space(10.0);
                let size = egui::vec2(96.0, 28.0);
                ui.horizontal(|ui| {
                    let spacing = ui.spacing().item_spacing.x;
                    let total = size.x * 2.0 + spacing;
                    let pad = ((ui.available_width() - total) / 2.0).max(0.0);
                    ui.add_space(pad);
                    if ui
                        .add_sized(size, egui::Button::new("Cancel"))
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        decision = Some(false);
                    }
                    if ui
                        .add_sized(size, egui::Button::new("Yes"))
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        decision = Some(true);
                    }
                });
            });
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            decision = Some(false);
        }
        match decision {
            Some(true) => {
                self.confirm = None;
                self.run_action(action);
            }
            Some(false) => self.confirm = None,
            None => {}
        }
    }

    fn system_config_dialog(&mut self, ctx: &egui::Context) {
        let Some(view) = self.config_view else {
            return;
        };
        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("system_config_backdrop"))
            .order(egui::Order::Middle)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (rect, _) =
                    ui.allocate_exact_size(screen.size(), egui::Sense::click_and_drag());
                ui.painter()
                    .rect_filled(rect, 0.0, egui::Color32::from_black_alpha(160));
            });
        let mut close = false;
        let mut scan = false;
        let title = match view {
            ConfigView::Startup => "Startup apps",
            ConfigView::Tasks => "Scheduled tasks",
        };
        egui::Window::new(title)
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(true)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_min_width(520.0);
                ui.horizontal(|ui| {
                    if ui.button("Scan this PC").clicked() {
                        scan = true;
                    }
                    ui.label("Checked items are in the snapshot; scan adds this PC's items unchecked.");
                });
                ui.add_space(6.0);
                egui::ScrollArea::vertical()
                    .max_height(420.0)
                    .show(ui, |ui| match view {
                        ConfigView::Startup => {
                            if let Some(config) = self.startup_config.as_mut() {
                                ui.label("Startup registry entries");
                                for (entry, checked) in &mut config.entries {
                                    ui.checkbox(
                                        checked,
                                        format!("{}  {}", entry.name, entry.command),
                                    );
                                }
                                ui.add_space(6.0);
                                ui.label("Startup folder shortcuts");
                                for (file, checked) in &mut config.files {
                                    let name = file
                                        .source
                                        .file_name()
                                        .map(|name| name.to_string_lossy().to_string())
                                        .unwrap_or_default();
                                    ui.checkbox(checked, format!("[{}] {name}", file.folder));
                                }
                            }
                        }
                        ConfigView::Tasks => {
                            if self.tasks_loading {
                                ui.label("Scanning scheduled tasks…");
                            } else if let Some(config) = self.tasks_config.as_mut() {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "Snapshot: {}",
                                        self.snapshot_dir
                                    ))
                                    .small(),
                                );
                                ui.label(
                                    egui::RichText::new(format!(
                                        "Saved tasks in this snapshot: {}",
                                        config.saved.len()
                                    ))
                                    .small(),
                                );
                                if config.saved.is_empty() {
                                    ui.label(
                                        egui::RichText::new(
                                            "No tasks/index.json was found in this snapshot folder.",
                                        )
                                        .small(),
                                    );
                                }
                                let saved = &config.saved;
                                for (task, checked) in &mut config.tasks {
                                    let suffix = if saved.contains(&task_key(task)) {
                                        "  (in snapshot)"
                                    } else {
                                        ""
                                    };
                                    ui.checkbox(
                                        checked,
                                        format!("{}{}{}", task.path, task.name, suffix),
                                    );
                                }
                            }
                        }
                    });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                    if ui.button("Apply").clicked() {
                        close = true;
                    }
                });
            });
        if scan {
            match view {
                ConfigView::Startup => self.merge_startup_scan(),
                ConfigView::Tasks => self.start_task_scan(),
            }
        }
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        if close {
            self.config_view = None;
        }
    }

    fn curated_dialog(&mut self, ctx: &egui::Context) {
        if !self.show_curated {
            return;
        }
        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("curated_backdrop"))
            .order(egui::Order::Middle)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (rect, _) =
                    ui.allocate_exact_size(screen.size(), egui::Sense::click_and_drag());
                ui.painter()
                    .rect_filled(rect, 0.0, egui::Color32::from_black_alpha(160));
            });
        let mut close = false;
        egui::Window::new("Curated debloat tweaks")
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label("Pick the tweaks the curated debloat should apply.");
                ui.add_space(6.0);
                ui.checkbox(
                    &mut self.tweaks.ai,
                    "AI (Recall, Copilot, Start web search)",
                );
                ui.checkbox(&mut self.tweaks.privacy, "Privacy and telemetry");
                ui.checkbox(
                    &mut self.tweaks.system,
                    "System and Explorer (long paths, Game DVR, widgets)",
                );
                ui.checkbox(&mut self.tweaks.onedrive, "Disable OneDrive sync");
                ui.checkbox(&mut self.curated_remove_apps, "Remove common bloat apps");
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                    if ui.button("Apply").clicked() {
                        close = true;
                    }
                });
            });
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        if close {
            self.show_curated = false;
        }
    }

    fn revert_dialog(&mut self, ctx: &egui::Context) {
        if !self.show_revert {
            return;
        }
        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("revert_backdrop"))
            .order(egui::Order::Middle)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (rect, _) =
                    ui.allocate_exact_size(screen.size(), egui::Sense::click_and_drag());
                ui.painter()
                    .rect_filled(rect, 0.0, egui::Color32::from_black_alpha(160));
            });
        let mut chosen = None;
        let mut close = false;
        egui::Window::new("Revert privacy script")
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label("Which revert script should run on this PC now?");
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Standard").clicked() {
                        chosen = Some(PrivacyFlavor::Standard);
                    }
                    if ui.button("Strict").clicked() {
                        chosen = Some(PrivacyFlavor::Strict);
                    }
                    if ui.button("All").clicked() {
                        chosen = Some(PrivacyFlavor::All);
                    }
                });
                ui.add_space(10.0);
                if ui
                    .add_sized(egui::vec2(140.0, 34.0), egui::Button::new("Cancel"))
                    .clicked()
                {
                    close = true;
                }
            });
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        if let Some(flavor) = chosen {
            self.run_privacy_revert(flavor);
            self.show_revert = false;
        } else if close {
            self.show_revert = false;
        }
    }

    fn run_privacy_revert(&mut self, flavor: PrivacyFlavor) {
        let temp = std::env::temp_dir().join("carryover-privacy-revert.bat");
        match save::write_privacy_revert(&temp, flavor) {
            Ok(true) => {
                let path = temp.to_string_lossy().replace('\'', "''");
                let script = format!(
                    "Start-Process -FilePath 'cmd.exe' -ArgumentList '/c','\"{path}\"' -Verb RunAs -WindowStyle Hidden"
                );
                match crate::util::run_ps(&script) {
                    Ok(captured) if captured.code == 0 => {
                        self.log
                            .push_str("Started the privacy revert (elevated).\n");
                    }
                    Ok(captured) => {
                        self.log.push_str(&format!(
                            "Privacy revert failed to start: {}\n",
                            captured.stderr.trim()
                        ));
                    }
                    Err(error) => {
                        self.log
                            .push_str(&format!("Privacy revert failed: {error:#}\n"));
                    }
                }
            }
            Ok(false) => self.log.push_str("No revert script available.\n"),
            Err(error) => self
                .log
                .push_str(&format!("Privacy revert failed: {error:#}\n")),
        }
    }

    fn build_startup_config(&self) -> StartupConfig {
        let saved = save::saved_startup(Path::new(self.snapshot_dir.trim()));
        let (entries, files) = save::discover_startup();
        StartupConfig {
            entries: entries
                .into_iter()
                .map(|entry| {
                    let checked = saved.entries.iter().any(|saved| {
                        saved.hive == entry.hive
                            && saved.key.eq_ignore_ascii_case(&entry.key)
                            && saved.name.eq_ignore_ascii_case(&entry.name)
                    });
                    (entry, checked)
                })
                .collect(),
            files: files
                .into_iter()
                .map(|file| {
                    let name = file
                        .source
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let checked = saved.files.iter().any(|(folder, saved)| {
                        folder == &file.folder && saved.eq_ignore_ascii_case(&name)
                    });
                    (file, checked)
                })
                .collect(),
        }
    }

    fn start_task_scan(&mut self) {
        if self.busy.is_some() {
            return;
        }
        let saved = save::saved_tasks(Path::new(self.snapshot_dir.trim()));
        let config = self.tasks_config.get_or_insert_with(|| TasksConfig {
            tasks: Vec::new(),
            saved: std::collections::HashSet::new(),
        });
        config.saved = saved.iter().map(task_key).collect();
        for task in &saved {
            if let Some((_, checked)) = config.tasks.iter_mut().find(|(existing, _)| {
                existing.name.eq_ignore_ascii_case(&task.name)
                    && existing.path.eq_ignore_ascii_case(&task.path)
            }) {
                *checked = true;
                continue;
            }
            config.tasks.push((task.clone(), true));
        }
        self.tasks_loading = true;
        self.config_view = Some(ConfigView::Tasks);
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        thread::spawn(move || {
            let discovered = save::discover_tasks();
            let _ = tx.send(Msg::Tasks(discovered));
        });
    }

    fn apply_tasks_discovered(&mut self, discovered: &[TaskEntry]) {
        let config = self.tasks_config.get_or_insert_with(|| TasksConfig {
            tasks: Vec::new(),
            saved: std::collections::HashSet::new(),
        });
        for task in discovered {
            let saved = config.saved.contains(&task_key(task));
            if let Some((_, checked)) = config.tasks.iter_mut().find(|(existing, _)| {
                existing.name.eq_ignore_ascii_case(&task.name)
                    && existing.path.eq_ignore_ascii_case(&task.path)
            }) {
                if saved {
                    *checked = true;
                }
                continue;
            }
            config.tasks.push((task.clone(), saved));
        }
        for (task, checked) in &mut config.tasks {
            if config.saved.contains(&task_key(task)) {
                *checked = true;
            }
        }
    }

    fn merge_startup_scan(&mut self) {
        let Some(config) = self.startup_config.as_mut() else {
            return;
        };
        let (entries, files) = save::discover_startup();
        for entry in entries {
            if config.entries.iter().any(|(existing, _)| {
                existing.hive == entry.hive
                    && existing.key.eq_ignore_ascii_case(&entry.key)
                    && existing.name.eq_ignore_ascii_case(&entry.name)
            }) {
                continue;
            }
            config.entries.push((entry, false));
        }
        for file in files {
            let name = file
                .source
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            if config.files.iter().any(|(existing, _)| {
                existing.folder == file.folder
                    && existing
                        .source
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default()
                        .eq_ignore_ascii_case(&name)
            }) {
                continue;
            }
            config.files.push((file, false));
        }
    }

    fn program_icon(&mut self, ctx: &egui::Context, spec: &str) -> Option<egui::TextureHandle> {
        if let Some(cached) = self.icons.get(spec) {
            return cached.clone();
        }
        let texture = icons::image(spec).map(|image| {
            ctx.load_texture(
                spec,
                image,
                egui::TextureOptions {
                    magnification: egui::TextureFilter::Linear,
                    minification: egui::TextureFilter::Linear,
                    ..Default::default()
                },
            )
        });
        self.icons.insert(spec.to_string(), texture.clone());
        texture
    }
}

impl eframe::App for HelperApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.pump(ctx);
        self.poll_package_search();
        if !ctx.wants_keyboard_input() {
            let (undo, redo) = ctx.input(|input| {
                let command = input.modifiers.command;
                let undo = command && !input.modifiers.shift && input.key_pressed(egui::Key::Z);
                let redo = (command && input.key_pressed(egui::Key::Y))
                    || (command && input.modifiers.shift && input.key_pressed(egui::Key::Z));
                (undo, redo)
            });
            if undo {
                self.undo();
            }
            if redo {
                self.redo();
            }
        }
        egui::TopBottomPanel::top("toolbar")
            .frame(
                egui::Frame::side_top_panel(&ctx.style())
                    .inner_margin(egui::Margin::symmetric(10.0, 8.0)),
            )
            .show(ctx, |ui| {
            ui.horizontal(|ui| {
                hint(ui.label("Snapshot"), "Folder this PC is saved into.");
                hint(
                    ui.add(egui::TextEdit::singleline(&mut self.snapshot_dir).desired_width(420.0)),
                    "Path of the snapshot folder. Copy this folder to the new Windows.",
                );
                if hint(ui.button("Browse"), "Pick the snapshot folder.").clicked() {
                    if let Some(path) = rfd::FileDialog::new().pick_folder() {
                        self.snapshot_dir = path.to_string_lossy().to_string();
                    }
                }
                ui.add_enabled_ui(self.busy.is_none(), |ui| {
                    if hint(
                        ui.button("Scan"),
                        "Read programs and folders from this PC. Checks you already set stay on.",
                    )
                    .clicked()
                        && self.confirm.is_none()
                    {
                        if snapshot_is_empty(&self.snapshot_dir) {
                            self.start_scan();
                        } else {
                            self.confirm = Some(ConfirmAction::Scan);
                        }
                    }
                    if hint(
                        ui.button("Load"),
                        "Open a snapshot and show the programs and folders it saved.",
                    )
                    .clicked()
                        && self.confirm.is_none()
                    {
                        if self.apps.is_empty() {
                            self.start_load();
                        } else {
                            self.confirm = Some(ConfirmAction::Load);
                        }
                    }
                    if hint(
                        ui.button("Save"),
                        "Write the checked programs and folders into the snapshot folder.",
                    )
                    .clicked()
                        && self.confirm.is_none()
                    {
                        self.confirm = Some(ConfirmAction::Save);
                    }
                });
                ui.with_layout(
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        let redo_enabled = self.busy.is_none() && !self.redo_stack.is_empty();
                        if ui
                            .add_enabled(redo_enabled, egui::Button::new("Redo"))
                            .clicked()
                        {
                            self.redo();
                        }
                        let undo_enabled = self.busy.is_none() && !self.undo_stack.is_empty();
                        if ui
                            .add_enabled(undo_enabled, egui::Button::new("Undo"))
                            .clicked()
                        {
                            self.undo();
                        }
                    },
                );
            });
            ui.horizontal(|ui| {
                hint(
                    ui.label("Filter"),
                    "Show programs whose name, package, or source contains this text.",
                );
                hint(
                    ui.text_edit_singleline(&mut self.filter),
                    "Leave this empty to show every program.",
                );
                if hint(
                    ui.button("Check shown"),
                    "Check every program that matches the filter.",
                )
                .clicked()
                    && self.confirm.is_none()
                {
                    self.confirm = Some(ConfirmAction::CheckShown);
                }
                if hint(
                    ui.button("Uncheck shown"),
                    "Uncheck every program that matches the filter.",
                )
                .clicked()
                    && self.confirm.is_none()
                {
                    self.confirm = Some(ConfirmAction::ClearShown);
                }
                if hint(
                    ui.button("Clear programs"),
                    "Remove matching programs from the list. An empty filter removes the whole list.",
                )
                .clicked()
                    && self.confirm.is_none()
                {
                    self.confirm = Some(ConfirmAction::ClearPrograms);
                }
                let hide_label = if self.hide_games {
                    "Show games"
                } else {
                    "Hide games"
                };
                if hint(
                    ui.button(hide_label),
                    "Hide or show game installs in the list. Nothing is removed.",
                )
                .clicked()
                    && self.confirm.is_none()
                {
                    self.toggle_games();
                }
                if hint(
                    ui.button("Remove games"),
                    "Remove Steam, Epic, and other game installs from the list. Rockstar Games SDK stays.",
                )
                .clicked()
                    && self.confirm.is_none()
                {
                    self.confirm = Some(ConfirmAction::RemoveGames);
                }
                hint(
                    ui.checkbox(&mut self.use_choco, "Use Chocolatey"),
                    "When off, CarryOver does not match exe apps to Chocolatey and skips choco packages on restore.",
                );
                hint(
                    ui.checkbox(&mut self.sequential_copy, "Sequential copy (HDD)"),
                    "Single-file-order copy. Usually faster on a hard disk with many small files, slower on an SSD.",
                );
            });
        });

        if self.show_log {
            egui::TopBottomPanel::bottom("log")
                .resizable(true)
                .default_height(180.0)
                .frame(
                    egui::Frame::side_top_panel(&ctx.style())
                        .inner_margin(egui::Margin::symmetric(10.0, 6.0)),
                )
                .show(ctx, |ui| {
                    scroll(ui, true, |ui| {
                        for line in self.log.lines() {
                            let lower = line.to_ascii_lowercase();
                            let color = if lower.contains("failed")
                                || lower.contains("error")
                                || lower.contains("missing")
                                || lower.contains("in use")
                            {
                                egui::Color32::from_rgb(248, 113, 113)
                            } else if lower.contains("copied")
                                || lower.contains("saved")
                                || lower.contains("updated")
                                || lower.contains("finished")
                                || lower.contains("ok")
                            {
                                egui::Color32::from_rgb(74, 222, 128)
                            } else if lower.contains("copying")
                                || lower.contains("updating")
                                || lower.contains("downloading")
                                || lower.contains("preparing")
                                || lower.contains("scanning")
                                || lower.contains("matching")
                                || lower.contains("reading")
                                || lower.contains("writing")
                            {
                                egui::Color32::from_rgb(125, 211, 252)
                            } else if lower.contains("skipped")
                                || lower.contains("kept")
                                || lower.contains("no ")
                                || lower.contains("debug")
                            {
                                egui::Color32::from_rgb(250, 204, 21)
                            } else {
                                egui::Color32::from_rgb(180, 185, 195)
                            };
                            ui.label(egui::RichText::new(line).monospace().color(color));
                        }
                    });
                });
        }

        egui::TopBottomPanel::bottom("status")
            .frame(
                egui::Frame::side_top_panel(&ctx.style())
                    .inner_margin(egui::Margin::symmetric(10.0, 5.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if let Some(text) = &self.busy {
                        let value = self.progress.clamp(0.0, 1.0);
                        let width = (ui.available_width() - 220.0).max(280.0);
                        ui.add(
                            egui::ProgressBar::new(value)
                                .desired_width(width)
                                .text(format!("{:.0}%  {text}", value * 100.0)),
                        );
                    } else {
                        let checked = self.apps.iter().filter(|app| app.checked).count();
                        ui.label(format!(
                            "{} programs ({} checked) - {} folder groups",
                            self.apps.len(),
                            checked,
                            self.files.len()
                        ));
                        if self.saved_bytes_estimate() > 0 {
                            ui.separator();
                            ui.label(self.estimate_label());
                        }
                    }
                    ui.separator();
                    let toggle = if self.show_log {
                        "Hide log"
                    } else {
                        "Show log"
                    };
                    if ui.button(toggle).clicked() {
                        self.show_log = !self.show_log;
                    }
                });
            });

        egui::SidePanel::right("options")
            .resizable(true)
            .default_width(360.0)
            .frame(
                egui::Frame::side_top_panel(&ctx.style())
                    .inner_margin(egui::Margin::symmetric(8.0, 6.0)),
            )
            .show(ctx, |ui| {
                scroll(ui, false, |ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    if self.busy.is_some() {
                        ui.label("Locked while a task is running. Progress and log are at the bottom.");
                        return;
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(&mut self.settings_tab, SettingsTab::Files, "Files");
                        ui.selectable_value(&mut self.settings_tab, SettingsTab::System, "System");
                        ui.selectable_value(
                            &mut self.settings_tab,
                            SettingsTab::Privacy,
                            "Privacy",
                        );
                        ui.selectable_value(
                            &mut self.settings_tab,
                            SettingsTab::Drivers,
                            "Drivers",
                        );
                        ui.selectable_value(&mut self.settings_tab, SettingsTab::Steps, "Steps");
                    });
                    ui.separator();
                    if self.settings_tab == SettingsTab::System {
                    hint(
                        ui.checkbox(
                            &mut self.look_checked,
                            "Wallpaper, color, taskbar, Explorer",
                        ),
                        "Save the wallpaper, accent color, taskbar alignment, and Explorer settings.",
                    );
                    hint(
                        ui.checkbox(&mut self.shortcuts, "Create Start Menu shortcuts on restore"),
                        "For saved exe apps, create a Start Menu shortcut when restore copies them back.",
                    );
                    ui.separator();
                    hint(
                        ui.label("Startup and taskbar"),
                        "Save programs that start with Windows and the pinned taskbar apps.",
                    );
                    ui.horizontal(|ui| {
                        hint(
                            ui.checkbox(&mut self.system.startup, "Startup apps"),
                            "Save Run registry entries and Startup folder shortcuts, then restore them.",
                        );
                        let label = if self.startup_config.is_some() {
                            "Configure… (custom)"
                        } else {
                            "Configure…"
                        };
                        if hint(ui.button(label), "Choose which startup apps are saved.").clicked() {
                            if self.startup_config.is_none() {
                                self.startup_config = Some(self.build_startup_config());
                            }
                            self.config_view = Some(ConfigView::Startup);
                        }
                    });
                    ui.horizontal(|ui| {
                        hint(
                            ui.checkbox(&mut self.system.scheduled_tasks, "Scheduled tasks"),
                            "Export non-Microsoft scheduled tasks and register them again on restore.",
                        );
                        let label = if self.tasks_config.is_some() {
                            "Configure… (custom)"
                        } else {
                            "Configure…"
                        };
                        if hint(ui.button(label), "Choose which scheduled tasks are saved.").clicked() {
                            self.start_task_scan();
                        }
                    });
                    hint(
                        ui.checkbox(&mut self.system.taskbar, "Taskbar pins"),
                        "Save pinned taskbar shortcuts and the taskband layout (best effort).",
                    );
                    }
                    if self.settings_tab == SettingsTab::Files {
                    hint(
                        ui.label("Folders and app configs"),
                        "Checked folders are saved into the snapshot. The switch below decides whether they are also copied back on restore.",
                    );
                    ui.label(
                        egui::RichText::new(
                            "Not saved: cache-like folders (Cache, Code Cache, GPUCache, ShaderCache, htmlcache, logs, Crashpad, Service Worker, node_modules, ...). Only config/state files are kept.",
                        )
                        .small(),
                    );
                    ui.label(
                        egui::RichText::new(
                            "Screenshot folders are listed in their own section below. They stay off until you check them.",
                        )
                        .small(),
                    );
                    hint(
                        ui.checkbox(
                            &mut self.restore_files,
                            "Copy saved folders back on restore",
                        ),
                        "On: restore copies the saved folders. Off: they are saved only.",
                    );
                    ui.horizontal(|ui| {
                        ui.label("Configs and folders:");
                        copy_plan_ui(ui, &mut self.files_mode);
                    });
                    ui.horizontal(|ui| {
                        hint(ui.label("Filter"), "Show configs whose name or path contains this text.");
                        hint(
                            ui.text_edit_singleline(&mut self.config_filter),
                            "Leave empty to show every config.",
                        );
                    });
                    ui.horizontal(|ui| {
                        if hint(
                            ui.button("Delete configs of unchecked apps"),
                            "Remove app config folders whose owning app is not checked AND the config itself is not checked. A config you checked by hand is kept.",
                        )
                        .clicked()
                        {
                            let checked: std::collections::HashSet<String> = self
                                .apps
                                .iter()
                                .filter(|app| app.checked)
                                .map(|app| app.name.to_lowercase())
                                .collect();
                            self.files.retain(|choice| match &choice.app {
                                Some(name) => {
                                    checked.contains(&name.to_lowercase()) || choice.checked
                                }
                                None => true,
                            });
                        }
                    });
                    let mut groups: Vec<(String, String, Vec<usize>)> = Vec::new();
                    let mut app_slots: HashMap<String, usize> = HashMap::new();
                    for (index, choice) in self.files.iter().enumerate() {
                        if let Some(app) = &choice.app {
                            if let Some(&slot) = app_slots.get(app) {
                                groups[slot].2.push(index);
                            } else {
                                app_slots.insert(app.clone(), groups.len());
                                groups.push((app.clone(), choice.label.clone(), vec![index]));
                            }
                        } else {
                            groups.push((
                                format!("row-{index}"),
                                choice.label.clone(),
                                vec![index],
                            ));
                        }
                    }
                    let mut remove_group = None;
                    let needle = self.config_filter.trim().to_ascii_lowercase();
                    for (slot, (key, label, indices)) in groups.iter().enumerate() {
                        let total_bytes: u64 =
                            indices.iter().map(|&index| self.files[index].bytes).sum();
                        let group_label = if indices.len() > 1 {
                            format!(
                                "{label} ({} folders, {})",
                                indices.len(),
                                format_bytes(total_bytes)
                            )
                        } else {
                            format!("{label} ({})", format_bytes(total_bytes))
                        };
                        let paths: Vec<String> = indices
                            .iter()
                            .map(|&index| self.files[index].source.display().to_string())
                            .collect();
                        let first = paths.first().cloned().unwrap_or_default();
                        let path_text = if paths.len() > 1 {
                            format!("{first}  (+{} more)", paths.len() - 1)
                        } else {
                            first
                        };
                        if !needle.is_empty()
                            && !label.to_ascii_lowercase().contains(&needle)
                            && !paths
                                .iter()
                                .any(|path| path.to_ascii_lowercase().contains(&needle))
                        {
                            continue;
                        }
                        let all_paths = paths.join("\n");
                        let mut checked = indices.iter().any(|&index| self.files[index].checked);
                        ui.horizontal(|ui| {
                            if hint(
                                ui.checkbox(&mut checked, ""),
                                "Include every folder of this app config in the snapshot.",
                            )
                            .changed()
                            {
                                for &index in indices {
                                    self.files[index].checked = checked;
                                }
                            }
                            if indices.len() > 1 {
                                let open = self.expanded_configs.contains(key);
                                if hint(
                                    ui.selectable_label(open, group_label),
                                    "Click to show or hide the folders of this app config.",
                                )
                                .clicked()
                                {
                                    if open {
                                        self.expanded_configs.remove(key);
                                    } else {
                                        self.expanded_configs.insert(key.clone());
                                    }
                                }
                            } else {
                                ui.label(group_label);
                            }
                            hint(ui.label(path_text), &all_paths);
                            if remove_button(ui) {
                                remove_group = Some(slot);
                            }
                        });
                        if indices.len() > 1 && self.expanded_configs.contains(key) {
                            for &index in indices {
                                ui.horizontal(|ui| {
                                    ui.add_space(26.0);
                                    let choice = &self.files[index];
                                    ui.label("-");
                                    ui.label(choice.source.display().to_string());
                                    ui.label(format_bytes(choice.bytes));
                                });
                            }
                        }
                    }
                    if let Some(slot) = remove_group {
                        let mut indices = groups[slot].2.clone();
                        indices.sort_unstable();
                        for &index in indices.iter().rev() {
                            self.files.remove(index);
                        }
                    }
                    ui.separator();
                    hint(
                        ui.label("Screenshots and captures"),
                        "Steam, Minecraft, Roblox, Xbox Game Bar, NVIDIA, Medal and common game screenshot folders. A save from another PC goes into a dated folder instead of overwriting the earlier screenshots.",
                    );
                    ui.horizontal(|ui| {
                        ui.label("Copy mode:");
                        copy_plan_ui(ui, &mut self.screenshots_mode);
                    });
                    let mut remove_screenshot = None;
                    for (index, choice) in self.screenshots.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            hint(
                                ui.checkbox(
                                    &mut choice.checked,
                                    format!("{} ({})", choice.label, format_bytes(choice.bytes)),
                                ),
                                "Include this screenshot folder in the snapshot.",
                            );
                            if remove_button(ui) {
                                remove_screenshot = Some(index);
                            }
                        });
                    }
                    if let Some(index) = remove_screenshot {
                        self.screenshots.remove(index);
                    }
                    ui.separator();
                    hint(
                        ui.label("Editor extensions"),
                        "Extensions for VS Code, VSCodium, and Cursor. Checked sets are installed on restore.",
                    );
                    for set in &mut self.extensions {
                        hint(
                            ui.checkbox(&mut set.checked, &set.label),
                            "Checked sets are saved and installed on restore.",
                        );
                    }
                    ui.separator();
                    hint(
                        ui.label("Bookmarks and extension lists"),
                        "Bookmark files and the list of browser extensions. Smaller than a full profile.",
                    );
                    ui.horizontal(|ui| {
                        ui.label("Copy mode:");
                        copy_plan_ui(ui, &mut self.bookmarks_mode);
                    });
                    let mut remove_bookmark = None;
                    for (index, choice) in self.bookmarks.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            row(
                                ui,
                                &mut choice.checked,
                                &choice.label,
                                choice.bytes,
                                "Include this bookmark and extension list.",
                            );
                            if remove_button(ui) {
                                remove_bookmark = Some(index);
                            }
                        });
                    }
                    if let Some(index) = remove_bookmark {
                        self.bookmarks.remove(index);
                    }
                    ui.separator();
                    hint(
                        ui.label("Full browser profiles"),
                        "The whole browser profile, including history and logins stored in it.",
                    );
                    ui.horizontal(|ui| {
                        ui.label("Copy mode:");
                        copy_plan_ui(ui, &mut self.profiles_mode);
                    });
                    let mut remove_profile = None;
                    for (index, choice) in self.profiles.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            row(
                                ui,
                                &mut choice.checked,
                                &choice.label,
                                choice.bytes,
                                "Include this whole browser profile.",
                            );
                            if remove_button(ui) {
                                remove_profile = Some(index);
                            }
                        });
                    }
                    if let Some(index) = remove_profile {
                        self.profiles.remove(index);
                    }
                    ui.separator();
                    hint(
                        ui.label("Standard folders"),
                        "Checked folders are saved into the snapshot. Use × to drop one. The switch above controls restore.",
                    );
                    let mut remove_standard = None;
                    for (index, choice) in self.standard_folders.iter_mut().enumerate() {
                        let bytes = self
                            .standard_sizes
                            .lock()
                            .ok()
                            .and_then(|map| map.get(&choice.source).copied())
                            .unwrap_or(0);
                        ui.horizontal(|ui| {
                            hint(
                                ui.checkbox(
                                    &mut choice.checked,
                                    format!("{} ({})", choice.label, format_bytes(bytes)),
                                ),
                                "Include this folder in the snapshot.",
                            );
                            if remove_button(ui) {
                                remove_standard = Some(index);
                            }
                        });
                    }
                    if let Some(index) = remove_standard {
                        self.standard_folders.remove(index);
                    }
                    ui.horizontal(|ui| {
                        let width = (ui.available_width() - 150.0).max(40.0);
                        hint(
                            ui.add(
                                egui::TextEdit::singleline(&mut self.extra_folder)
                                    .desired_width(width),
                            ),
                            "Type a folder path, or use Browse.",
                        );
                        if hint(ui.button("Browse"), "Pick a folder and add it to the list.")
                            .clicked()
                        {
                            if let Some(path) = rfd::FileDialog::new().pick_folder() {
                                self.add_folder_path(path);
                            }
                        }
                        if hint(ui.button("Add"), "Add the path in the box. It is stored on the next Save.")
                            .clicked()
                        {
                            let path = PathBuf::from(self.extra_folder.trim());
                            self.add_folder_path(path);
                        }
                    });
                    }
                    if self.settings_tab == SettingsTab::Privacy {
                    ui.separator();
                    hint(
                        ui.label("Privacy script (privacy.sexy)"),
                        "Embedded privacy.sexy script written as privacy-script.bat on restore.",
                    );
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut self.privacy, PrivacyFlavor::None, "None");
                        ui.radio_value(&mut self.privacy, PrivacyFlavor::Standard, "Standard");
                        ui.radio_value(&mut self.privacy, PrivacyFlavor::Strict, "Strict");
                        ui.radio_value(&mut self.privacy, PrivacyFlavor::All, "All");
                    });
                    if hint(
                        ui.button("Revert privacy script…"),
                        "Undo a previously applied privacy script on this PC. Only useful if it was already run once.",
                    )
                    .clicked()
                    {
                        self.show_revert = true;
                    }
                    hint(
                        ui.label("Debloat"),
                        "Choose an optional debloat script for restore.",
                    );
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut self.debloat, DebloatChoice::None, "None");
                        ui.radio_value(&mut self.debloat, DebloatChoice::Curated, "Curated");
                        ui.radio_value(
                            &mut self.debloat,
                            DebloatChoice::Win11Debloat,
                            "Win11Debloat",
                        );
                        if hint(
                            ui.button("Configure curated…"),
                            "Choose which tweaks the curated debloat applies.",
                        )
                        .clicked()
                        {
                            self.show_curated = true;
                        }
                    });
                    }
                    if self.settings_tab == SettingsTab::Drivers {
                    ui.separator();
                    hint(
                        ui.label("Drivers"),
                        "Online: at restore, download only the drivers this PC needs (needs internet). Offline: use this PC's own drivers copied into the snapshot; no internet, but it will not cover a different PC.",
                    );
                    ui.horizontal(|ui| {
                        hint(
                            ui.radio_value(&mut self.drivers, DriverMode::Online, "Online"),
                            "Download the needed drivers at restore. Needs internet.",
                        );
                        hint(
                            ui.radio_value(&mut self.drivers, DriverMode::Offline, "Offline"),
                            "Copy this PC's drivers into the snapshot and install them offline. Machine-specific: not for a different PC.",
                        );
                    });
                    if self.drivers == DriverMode::Offline {
                        ui.label("Offline = this PC only: the Save downloads this PC's clean drivers (NVIDIA/Lenovo/SDIO packs) and copies the local driver cache into the snapshot.");
                    }
                    if hint(
                        ui.button("Delete offline drivers from snapshot"),
                        "Removes snapshot\\drivers (NVIDIA, Lenovo, SDIO packs) and switches the manifest to Online drivers.",
                    )
                    .clicked()
                        && self.confirm.is_none()
                    {
                        self.confirm = Some(ConfirmAction::DeleteDrivers);
                    }
                    }
                    if self.settings_tab == SettingsTab::System {
                    ui.separator();
                    hint(
                        ui.label("Custom scripts"),
                        "Extra .bat/.cmd/.ps1 files copied into the snapshot scripts\\ folder and run on restore.",
                    );
                    if hint(ui.button("Add script…"), "Pick scripts to run on restore.").clicked() {
                        if let Some(paths) = rfd::FileDialog::new()
                            .add_filter("Scripts", &["bat", "cmd", "ps1"])
                            .pick_files()
                        {
                            for path in paths {
                                if !self.custom_scripts.contains(&path) {
                                    self.custom_scripts.push(path);
                                }
                            }
                        }
                    }
                    let mut remove_script = None;
                    for (index, path) in self.custom_scripts.iter().enumerate() {
                        let name = path
                            .file_name()
                            .map(|name| name.to_string_lossy().to_string())
                            .unwrap_or_else(|| path.display().to_string());
                        ui.horizontal(|ui| {
                            ui.label(name);
                            if remove_button(ui) {
                                remove_script = Some(index);
                            }
                        });
                    }
                    if let Some(index) = remove_script {
                        let path = self.custom_scripts.remove(index);
                        let scripts = Path::new(self.snapshot_dir.trim()).join("scripts");
                        let mut removed = false;
                        if path.parent().is_some_and(|parent| same_folder(parent, &scripts)) {
                            removed = std::fs::remove_file(&path).is_ok();
                        } else if let Some(name) = path.file_name() {
                            let generated = name
                                .to_string_lossy()
                                .eq_ignore_ascii_case("privacy-script.bat")
                                || name
                                    .to_string_lossy()
                                    .eq_ignore_ascii_case("00-debloat-curated.bat");
                            if !generated {
                                let copy = scripts.join(Path::new(name));
                                if copy.is_file() {
                                    removed = std::fs::remove_file(&copy).is_ok();
                                }
                            }
                        }
                        if removed {
                            self.log.push_str(&format!(
                                "Deleted {} from the snapshot scripts folder.\n",
                                path.display()
                            ));
                        }
                    }
                    }
                    if self.settings_tab == SettingsTab::Steps {
                        ui.separator();
                        ui.label("Run one save step manually");
                        ui.horizontal_wrapped(|ui| {
                            if ui.button("Save apps now").clicked() {
                                self.start_step(save::SaveStep::Apps);
                            }
                            if ui.button("Save files/configs now").clicked() {
                                self.start_step(save::SaveStep::Files);
                            }
                            if ui.button("Save system now").clicked() {
                                self.start_step(save::SaveStep::System);
                            }
                            if ui.button("Save privacy + debloat now").clicked() {
                                self.start_step(save::SaveStep::Privacy);
                            }
                            if ui.button("Prepare offline drivers now").clicked() {
                                self.start_step(save::SaveStep::Drivers);
                            }
                        });
                        ui.label("Restore steps: carryover.exe restore --snapshot <folder> --step apps|files|system|drivers|packages|privacy|extensions|bookmarks|profiles|settings|cursors|tweaks|scripts");
                    }
                });
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            hint(
                ui.heading("Programs"),
                "Checked programs are written into the snapshot and installed on restore.",
            );
            if self.busy.is_some() {
                ui.label("Locked while a task is running. Progress and log are at the bottom.");
                return;
            }
            ui.horizontal(|ui| {
                ui.label("App folders:");
                copy_plan_ui(ui, &mut self.apps_mode);
            });
            self.add_package_ui(ui);
            let filter = self.filter.clone();
            let hide_games = self.hide_games;
            let shown: Vec<usize> = self
                .apps
                .iter()
                .enumerate()
                .filter(|(_, app)| matches_filter(app, &filter) && !(hide_games && app.game))
                .map(|(index, _)| index)
                .collect();
            let specs: Vec<String> = shown
                .iter()
                .filter_map(|index| self.apps[*index].icon.clone())
                .collect();
            for spec in specs {
                let _ = self.program_icon(ctx, &spec);
            }
            scroll(ui, false, |ui| {
                for (row, index) in shown.into_iter().enumerate() {
                    let note = self.apps[index].note.clone().unwrap_or_default();
                    let version = self.apps[index].version.clone().unwrap_or_default();
                    let source = self.apps[index].source.label().to_string();
                    let name = self.apps[index].name.clone();
                    let id = self.apps[index].id.clone();
                    let spec = self.apps[index].icon.clone();
                    let texture = spec.and_then(|spec| self.icons.get(&spec).cloned().flatten());
                    let payload = if self.apps[index].source == AppSource::Exe {
                        let bytes = self.apps[index].payload_bytes;
                        if bytes == 0 {
                            String::new()
                        } else if bytes > APP_SAVE_LIMIT {
                            format!(" [{} - large, check to save anyway]", format_bytes(bytes))
                        } else {
                            format!(" [{}]", format_bytes(bytes))
                        }
                    } else {
                        String::new()
                    };
                    let label = format!("[{source}] {name} {id} {version}{payload} {note}");
                    let fill = if row % 2 == 0 {
                        egui::Color32::from_rgb(36, 40, 49)
                    } else {
                        egui::Color32::TRANSPARENT
                    };
                    egui::Frame::none()
                        .fill(fill)
                        .rounding(egui::Rounding::same(4.0))
                        .inner_margin(egui::Margin::symmetric(6.0, 3.0))
                        .show(ui, |ui| {
                            let width = ui.available_width();
                            ui.set_min_width(width);
                            ui.horizontal(|ui| {
                                hint(
                                    ui.checkbox(&mut self.apps[index].checked, "")
                                        .on_hover_cursor(egui::CursorIcon::PointingHand),
                                    "Include this program in the snapshot.",
                                );
                                if let Some(texture) = &texture {
                                    ui.add(
                                        egui::Image::new(texture)
                                            .fit_to_exact_size(egui::vec2(16.0, 16.0)),
                                    );
                                }
                                ui.label(label);
                            });
                        });
                }
            });
        });
        self.confirm_dialog(ctx);
        self.system_config_dialog(ctx);
        self.revert_dialog(ctx);
        self.curated_dialog(ctx);
        self.track_undo();
        if self.busy.is_some() || self.tasks_loading || self.add_searching {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
    }
}

fn merge_choices(previous: Vec<FileChoice>, mut scanned: Vec<FileChoice>) -> Vec<FileChoice> {
    for old in previous {
        if let Some(found) = scanned
            .iter_mut()
            .find(|item| item.source == old.source || item.label == old.label)
        {
            if old.checked {
                found.checked = true;
            }
            found.restore = old.restore;
        } else {
            scanned.push(old);
        }
    }
    scanned
}

fn merge_extensions(
    previous: Vec<ExtensionChoice>,
    mut scanned: Vec<ExtensionChoice>,
) -> Vec<ExtensionChoice> {
    for old in previous {
        if let Some(found) = scanned.iter_mut().find(|item| item.editor == old.editor) {
            if old.checked {
                found.checked = true;
            }
        } else {
            scanned.push(old);
        }
    }
    scanned
}

fn scroll(ui: &mut egui::Ui, stick_to_bottom: bool, add: impl FnOnce(&mut egui::Ui)) {
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .stick_to_bottom(stick_to_bottom)
        .show(ui, add);
}

fn copy_plan_ui(ui: &mut egui::Ui, plan: &mut CopyPlan) {
    hint(
        ui.radio_value(plan, CopyPlan::Keep, "Keep"),
        "Leave the snapshot copy untouched for this section.",
    );
    hint(
        ui.radio_value(plan, CopyPlan::Update, "Update"),
        "Copy new and changed files. Files removed from the source stay in the snapshot.",
    );
    hint(
        ui.radio_value(plan, CopyPlan::Synchronize, "Synchronize"),
        "Make the snapshot copy match the source and delete files that no longer exist there.",
    );
}

fn hint(response: egui::Response, text: &str) -> egui::Response {
    let response = response.on_hover_text(text);
    if response.sense.click && !response.sense.drag {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

fn remove_button(ui: &mut egui::Ui) -> bool {
    hint(ui.small_button("x"), "Remove this from the list.").clicked()
}

fn row(ui: &mut egui::Ui, checked: &mut bool, label: &str, bytes: u64, tip: &str) {
    hint(
        ui.checkbox(checked, format!("{label} ({})", format_bytes(bytes))),
        tip,
    );
}

fn snapshot_is_empty(dir: &str) -> bool {
    let path = Path::new(dir.trim());
    match std::fs::read_dir(path) {
        Ok(mut entries) => entries.next().is_none(),
        Err(_) => true,
    }
}

fn matches_filter(app: &AppEntry, filter: &str) -> bool {
    let filter = filter.trim().to_ascii_lowercase();
    if filter.is_empty() {
        return true;
    }
    app.name.to_ascii_lowercase().contains(&filter)
        || app.id.to_ascii_lowercase().contains(&filter)
        || app.source.label().contains(&filter)
}

fn set_shown(apps: &mut [AppEntry], filter: &str, checked: bool) {
    for app in apps.iter_mut().filter(|app| matches_filter(app, filter)) {
        app.checked = checked;
    }
}

fn empty_look() -> LookSettings {
    LookSettings {
        wallpaper: None,
        accent: None,
        apps_light: None,
        system_light: None,
        transparency: None,
        taskbar_alignment: None,
        show_hidden: None,
        hide_file_ext: None,
    }
}
