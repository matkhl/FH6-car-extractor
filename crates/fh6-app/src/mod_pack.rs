use bevy::prelude::*;
use bevy_egui::egui;
use fh6_core::{mod_pack::export_mod_pack, Config, GameInstall};
use std::path::Path;
use std::sync::{mpsc, Mutex};

enum Update {
    Progress(String),
    Done(String),
}

#[derive(Resource, Default)]
pub struct PackExport {
    receiver: Option<Mutex<mpsc::Receiver<Update>>>,
    message: String,
}

impl PackExport {
    pub fn show(&mut self, ui: &mut egui::Ui, install: Option<&GameInstall>, config: &Config) {
        if let Some(receiver) = self.receiver.as_mut() {
            let receiver = receiver.get_mut().unwrap();
            loop {
                match receiver.try_recv() {
                    Ok(Update::Progress(msg)) => self.message = msg,
                    Ok(Update::Done(msg)) => {
                        self.message = msg;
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
            ui.label(&self.message);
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
        self.receiver = Some(Mutex::new(receiver));
        std::thread::spawn(move || {
            let result = export_mod_pack(&install, &workspace, &cars, &path, |line| {
                let _ = sender.send(Update::Progress(line.into()));
            });
            let message = match result {
                Ok(pack) => pack.to_string(),
                Err(e) => format!("Export failed: {e}"),
            };
            let _ = sender.send(Update::Done(message));
        });
    }
}
