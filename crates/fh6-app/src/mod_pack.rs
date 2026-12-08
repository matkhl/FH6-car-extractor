use bevy::prelude::*;
use bevy_egui::egui;
use fh6_core::mod_pack::{export_mod_pack, PackOptions};
use fh6_core::{Config, GameInstall};
use std::path::Path;
use std::sync::{mpsc, Mutex};

enum Update {
    Progress(String),
    Done(String, bool),
}

#[derive(Resource, Default)]
pub struct PackExport {
    receiver: Option<Mutex<mpsc::Receiver<Update>>>,
    message: String,
    /// Set when the finished pack lacks driving audio for some car.
    incomplete: bool,
    options: PackOptions,
}

impl PackExport {
    pub fn show(&mut self, ui: &mut egui::Ui, install: Option<&GameInstall>, config: &Config) {
        if let Some(receiver) = self.receiver.as_mut() {
            let receiver = receiver.get_mut().unwrap();
            loop {
                match receiver.try_recv() {
                    Ok(Update::Progress(msg)) => self.message = msg,
                    Ok(Update::Done(msg, incomplete)) => {
                        self.message = msg;
                        self.incomplete = incomplete;
                        self.receiver = None;
                        break;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.message = "Export interrupted".into();
                        self.receiver = None;
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
        }
        ui.checkbox(&mut self.options.glb, "Also write one GLB per car");
        ui.checkbox(&mut self.options.source_zip, "Include the original game archives (source.zip)");
        let count = config.selected_cars.len();
        let enabled = self.receiver.is_none() && count > 0 && install.is_some();
        if ui
            .add_enabled(
                enabled,
                egui::Button::new(format!("Export mod pack ({count})")),
            )
            .clicked()
        {
            if let Some(parent) = rfd::FileDialog::new()
                .set_directory(config.workspace())
                .set_title("Choose where to create the car mod pack")
                .pick_folder()
            {
                self.start(install.unwrap().clone(), config, &parent);
            }
        }
        if !self.message.is_empty() {
            if self.incomplete {
                ui.colored_label(egui::Color32::from_rgb(235, 110, 100), &self.message);
            } else {
                ui.label(&self.message);
            }
        }
        if self.receiver.is_none() && matches!(fh6_core::audio_decode::audio_reader(), Ok(None)) {
            ui.colored_label(
                egui::Color32::from_rgb(235, 110, 100),
                "The audio reader is not installed: encrypted engine loops will not be decoded.",
            );
        }
    }

    fn start(&mut self, install: GameInstall, config: &Config, parent: &Path) {
        let cars = config.selected_cars.clone();
        let workspace = config.workspace();
        let mut path = parent.join("FH6-car-pack");
        let mut suffix = 2;
        while path.exists() {
            path = parent.join(format!("FH6-car-pack-{suffix}"));
            suffix += 1;
        }
        let (sender, receiver) = mpsc::channel();
        self.message = "Preparing export…".into();
        self.incomplete = false;
        let options = self.options.clone();
        self.receiver = Some(Mutex::new(receiver));
        std::thread::spawn(move || {
            let result = export_mod_pack(&install, &workspace, &cars, &path, &options, |line| {
                let _ = sender.send(Update::Progress(line.into()));
            });
            let (message, incomplete) = match result {
                Ok(pack) => (pack.to_string(), !pack.incomplete_audio.is_empty()),
                Err(e) => (format!("Export failed: {e}"), true),
            };
            let _ = sender.send(Update::Done(message, incomplete));
        });
    }
}
