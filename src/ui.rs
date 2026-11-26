use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use anyhow::Result;
use eframe::egui;

use crate::model::{format_bytes, AppEntry, ExtensionChoice, FileChoice, LookSettings, ScanResult};
use crate::save::{self, SaveRequest};
use crate::scan;

enum Msg {
    ScanDone(Box<Result<ScanResult>>),
    SaveDone(Result<()>),
}

pub fn launch() -> Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1120.0, 780.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Reinstall Helper",
        options,
        Box::new(|_cc| Ok(Box::new(HelperApp::new()))),
    )
    .map_err(|error| anyhow::anyhow!("{error}"))
}

struct HelperApp {
    snapshot_dir: String,
    filter: String,
    extra_folder: String,
    apps: Vec<AppEntry>,
    files: Vec<FileChoice>,
    extensions: Vec<ExtensionChoice>,
    bookmarks: Vec<FileChoice>,
    profiles: Vec<FileChoice>,
    look: LookSettings,
    look_checked: bool,
    log: String,
    busy: bool,
    rx: Option<Receiver<Msg>>,
}

impl HelperApp {
    fn new() -> Self {
        let default_dir = crate::util::user_dir("reinstall-snapshot")
            .map(|path| path.to_string_lossy().to_string())
            .unwrap_or_default();
        Self {
            snapshot_dir: default_dir,
            filter: String::new(),
            extra_folder: String::new(),
            apps: Vec::new(),
            files: Vec::new(),
            extensions: Vec::new(),
            bookmarks: Vec::new(),
            profiles: Vec::new(),
            look: empty_look(),
            look_checked: false,
            log: "Scan this PC, check what should survive the reinstall, then Save.\n".to_string(),
            busy: false,
            rx: None,
        }
    }

    fn pump(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.rx.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(Msg::ScanDone(result)) => {
                self.busy = false;
                match *result {
                    Ok(scan) => {
                        self.apps = scan.apps;
                        self.files = scan.files;
                        self.extensions = scan.extensions;
                        self.bookmarks = scan.bookmarks;
                        self.profiles = scan.browser_profiles;
                        self.look = scan.look;
                        for note in scan.notes {
                            self.log.push_str(&note);
                            self.log.push('\n');
                        }
                        self.log
                            .push_str(&format!("Found {} programs.\n", self.apps.len()));
                    }
                    Err(error) => self.log.push_str(&format!("Scan failed: {error:#}\n")),
                }
            }
            Ok(Msg::SaveDone(result)) => {
                self.busy = false;
                match result {
                    Ok(()) => self.log.push_str(
                        "Snapshot saved. After Windows is back, run restore.cmd in that folder.\n",
                    ),
                    Err(error) => self.log.push_str(&format!("Save failed: {error:#}\n")),
                }
            }
            Err(TryRecvError::Empty) => self.rx = Some(rx),
            Err(TryRecvError::Disconnected) => self.busy = false,
        }
        if self.busy {
            ctx.request_repaint();
        }
    }

    fn start_scan(&mut self) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.log
            .push_str("Scanning installed programs and config folders.\n");
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        thread::spawn(move || {
            let _ = tx.send(Msg::ScanDone(Box::new(scan::scan())));
        });
    }

    fn start_save(&mut self) {
        if self.busy {
            return;
        }
        self.busy = true;
        let request = SaveRequest {
            dir: PathBuf::from(&self.snapshot_dir),
            apps: self.apps.clone(),
            files: self.files.clone(),
            extensions: self.extensions.clone(),
            look: self.look.clone(),
            look_checked: self.look_checked,
            bookmarks: self.bookmarks.clone(),
            profiles: self.profiles.clone(),
        };
        self.log.push_str("Saving the checked items.\n");
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        thread::spawn(move || {
            let _ = tx.send(Msg::SaveDone(save::save(&request)));
        });
    }
}

impl eframe::App for HelperApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.pump(ctx);
        egui::TopBottomPanel::top("toolbar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Snapshot");
                ui.add(egui::TextEdit::singleline(&mut self.snapshot_dir).desired_width(420.0));
                if ui.button("Browse").clicked() {
                    if let Some(path) = rfd::FileDialog::new().pick_folder() {
                        self.snapshot_dir = path.to_string_lossy().to_string();
                    }
                }
                ui.add_enabled_ui(!self.busy, |ui| {
                    if ui.button("Scan").clicked() {
                        self.start_scan();
                    }
                    if ui.button("Save").clicked() {
                        self.start_save();
                    }
                });
                if self.busy {
                    ui.spinner();
                }
            });
            ui.horizontal(|ui| {
                ui.label("Filter");
                ui.text_edit_singleline(&mut self.filter);
                if ui.button("Check shown").clicked() {
                    set_shown(&mut self.apps, &self.filter, true);
                }
                if ui.button("Clear shown").clicked() {
                    set_shown(&mut self.apps, &self.filter, false);
                }
            });
        });

        egui::TopBottomPanel::bottom("log")
            .resizable(true)
            .default_height(180.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        ui.monospace(&self.log);
                    });
            });

        egui::SidePanel::right("options")
            .resizable(true)
            .default_width(360.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.heading("Files and settings");
                    ui.checkbox(
                        &mut self.look_checked,
                        "Wallpaper, color, taskbar, Explorer",
                    );
                    ui.separator();
                    for choice in &mut self.files {
                        row(ui, &mut choice.checked, &choice.label, choice.bytes);
                    }
                    ui.separator();
                    ui.label("Editor extensions");
                    for set in &mut self.extensions {
                        ui.checkbox(&mut set.checked, &set.label);
                    }
                    ui.separator();
                    ui.label("Bookmarks and extension lists");
                    for choice in &mut self.bookmarks {
                        row(ui, &mut choice.checked, &choice.label, choice.bytes);
                    }
                    ui.separator();
                    ui.label("Full browser profiles");
                    for choice in &mut self.profiles {
                        row(ui, &mut choice.checked, &choice.label, choice.bytes);
                    }
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.text_edit_singleline(&mut self.extra_folder);
                        if ui.button("Add folder").clicked() {
                            let path = PathBuf::from(self.extra_folder.trim());
                            if path.is_dir() {
                                let bytes = crate::util::dir_size(&path);
                                let label = path
                                    .file_name()
                                    .map(|name| name.to_string_lossy().to_string())
                                    .unwrap_or_else(|| path.display().to_string());
                                self.files.push(FileChoice {
                                    label,
                                    source: path,
                                    restore_to: None,
                                    bytes,
                                    checked: true,
                                });
                                self.extra_folder.clear();
                            } else {
                                self.log.push_str("That folder does not exist.\n");
                            }
                        }
                    });
                });
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("Programs");
            egui::ScrollArea::vertical().show(ui, |ui| {
                for app in self
                    .apps
                    .iter_mut()
                    .filter(|app| matches_filter(app, &self.filter))
                {
                    let note = app.note.as_deref().unwrap_or("");
                    let version = app.version.as_deref().unwrap_or("");
                    let label = format!(
                        "[{}] {} {} {version} {note}",
                        app.source.label(),
                        app.name,
                        app.id
                    );
                    ui.checkbox(&mut app.checked, label);
                }
            });
        });
    }
}

fn row(ui: &mut egui::Ui, checked: &mut bool, label: &str, bytes: u64) {
    ui.checkbox(checked, format!("{label} ({})", format_bytes(bytes)));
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
