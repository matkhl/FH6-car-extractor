//! The window layout: a toolbar, the car library on the left, an inspector on
//! the right, a status bar, and the 3D view in between.

use crate::audio::EngineAudio;
use crate::camera::{CameraRig, Mode, Shot};
use crate::lights::CarLights;
use crate::loading::PreviewJob;
use crate::mod_pack::PackExport;
use crate::scene::{Environment, SceneSettings};
use crate::vehicle::{Car, PanelSounds};
use crate::{names, AppState, LoadedCar, PartAnim, UiFocus};
use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts, EguiPrimaryContextPass};
use fh6_core::GameInstall;
use std::collections::BTreeSet;

pub fn install(app: &mut App) {
    app.init_resource::<UiState>().add_systems(EguiPrimaryContextPass, ui);
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Car,
    Lighting,
    Audio,
    Export,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Filter {
    #[default]
    All,
    Extracted,
    InPack,
}

#[derive(Resource)]
pub struct UiState {
    tab: Tab,
    filter: Filter,
    pub hints: bool,
    pub settings_open: bool,
    /// The car highlighted with the arrow keys, and seconds until it loads.
    pending: Option<(String, f32)>,
    scroll_to: Option<String>,
}

impl Default for UiState {
    fn default() -> Self {
        Self { tab: Tab::Car, filter: Filter::All, hints: true, settings_open: false, pending: None, scroll_to: None }
    }
}

const RED: egui::Color32 = egui::Color32::from_rgb(235, 110, 100);
const GREEN: egui::Color32 = egui::Color32::from_rgb(120, 200, 130);
const DIM: egui::Color32 = egui::Color32::from_gray(140);
const ACCENT: egui::Color32 = egui::Color32::from_rgb(110, 170, 255);

struct Row {
    name: String,
    display: String,
    maker: String,
    size_mb: f64,
    extracted: bool,
}

#[allow(clippy::too_many_arguments)]
fn ui(
    mut contexts: EguiContexts,
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    mut state: ResMut<AppState>,
    mut view: ResMut<UiState>,
    mut focus: ResMut<UiFocus>,
    mut rig: ResMut<CameraRig>,
    mut lights: ResMut<CarLights>,
    mut scene: ResMut<SceneSettings>,
    mut pack: ResMut<PackExport>,
    mut audio: ResMut<EngineAudio>,
    mut car: ResMut<Car>,
    mut anim: ResMut<PartAnim>,
    mut panel_sounds: ResMut<PanelSounds>,
    job: Res<PreviewJob>,
    loaded: Res<LoadedCar>,
) -> Result {
    let ctx = contexts.ctx_mut()?.clone();
    let typing = ctx.egui_wants_keyboard_input();
    if !typing && keys.just_pressed(KeyCode::KeyH) {
        view.hints = !view.hints;
    }
    if state.install.is_none() && state.config.game_dir.is_none() && !state.settings_prompted {
        state.settings_prompted = true;
        view.settings_open = true;
    }

    let rows = library_rows(&state, view.filter);
    // Arrow keys move through the list; the highlighted car loads once the keys rest.
    if !typing {
        let current = view
            .pending
            .as_ref()
            .map(|(n, _)| n.clone())
            .or_else(|| job.loading.clone())
            .or_else(|| state.preview_loaded.clone());
        let index = current.and_then(|c| rows.iter().position(|r| r.name == c));
        let step = if keys.just_pressed(KeyCode::ArrowDown) {
            Some(1i32)
        } else if keys.just_pressed(KeyCode::ArrowUp) {
            Some(-1)
        } else {
            None
        };
        if let (Some(step), false) = (step, rows.is_empty()) {
            let next = match index {
                Some(i) => (i as i32 + step).clamp(0, rows.len() as i32 - 1) as usize,
                None => 0,
            };
            view.pending = Some((rows[next].name.clone(), 0.35));
            view.scroll_to = Some(rows[next].name.clone());
        }
        if keys.just_pressed(KeyCode::Enter) {
            if let Some((name, _)) = view.pending.take() {
                state.preview_request = Some(name);
            }
        }
    }
    if let Some((name, wait)) = &mut view.pending {
        *wait -= time.delta_secs();
        if *wait <= 0.0 {
            state.preview_request = Some(name.clone());
            view.pending = None;
        }
    }

    let mut root = egui::Ui::new(ctx.clone(), "root_ui".into(), egui::UiBuilder::new().max_rect(ctx.viewport_rect()));

    // Side panels share the width with the 3D view and never squeeze it below a third.
    let width = ctx.viewport_rect().width();
    let side_max = (width * 0.33).max(200.0);
    egui::Panel::top("toolbar").show(&mut root, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.strong("FH6 Car Extractor");
            ui.separator();
            ui.label("LOD");
            let mut lod = state.lod;
            for l in 0..=2u8 {
                ui.selectable_value(&mut lod, l, l.to_string())
                    .on_hover_text(["Full detail", "Medium detail", "Low detail"][l as usize]);
            }
            if lod != state.lod {
                state.lod = lod;
                if state.preview_request.is_none() {
                    state.preview_request = state.preview_loaded.clone();
                }
            }
            ui.separator();
            for env in Environment::ALL {
                ui.selectable_value(&mut scene.environment, env, env.label());
            }
            ui.separator();
            if ui.selectable_label(rig.mode == Mode::Chase, "Chase").on_hover_text("C").clicked() {
                rig.mode = if rig.mode == Mode::Chase { Mode::Orbit } else { Mode::Chase };
            }
            ui.toggle_value(&mut rig.turntable, "Turntable").on_hover_text("T");
            if ui.button("Frame").on_hover_text("F").clicked() {
                rig.frame();
            }
            // Right-align when there is room; wrap onto a second row when there is not.
            let spare = ui.available_size_before_wrap().x - 240.0;
            if spare > 0.0 {
                ui.add_space(spare);
            }
            ui.toggle_value(&mut view.hints, "Controls").on_hover_text("H");
            if ui.button("⚙ Settings").clicked() {
                view.settings_open = true;
            }
        });
    });

    egui::Panel::bottom("status").show(&mut root, |ui| {
        ui.horizontal(|ui| {
            if job.loading.is_some() {
                ui.spinner();
            }
            ui.label(&state.status);
            if !state.preview_warnings.is_empty() {
                ui.separator();
                ui.colored_label(egui::Color32::from_rgb(230, 190, 90), format!("{} asset warnings", state.preview_warnings.len()))
                    .on_hover_text(state.preview_warnings.join("\n"));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new(format!("build {}", fh6_core::BUILD_ID)).color(DIM));
            });
        });
    });

    egui::Panel::left("library").resizable(true).default_size(290.0).size_range(200.0..=side_max).show(&mut root, |ui| {
        library(ui, &mut state, &mut view, &rows, job.loading.as_deref());
    });

    egui::Panel::right("inspector").resizable(true).default_size(320.0).size_range(220.0..=side_max).show(&mut root, |ui| {
        ui.horizontal(|ui| {
            for (tab, label) in [(Tab::Car, "Car"), (Tab::Lighting, "Lighting"), (Tab::Audio, "Audio"), (Tab::Export, "Export")] {
                ui.selectable_value(&mut view.tab, tab, label);
            }
        });
        ui.separator();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match view.tab {
            Tab::Car => car_tab(ui, &state, &job, &mut rig, &loaded, &mut car, &mut anim, &mut panel_sounds),
            Tab::Lighting => lighting_tab(ui, &mut scene, &mut lights),
            Tab::Audio => audio_tab(ui, &mut audio, &car, state.preview_loaded.is_some()),
            Tab::Export => export_tab(ui, &mut state, &mut pack),
        });
    });

    let viewport = root.available_rect_before_wrap();
    rig.viewport = Some(Rect::new(viewport.min.x, viewport.min.y, viewport.max.x, viewport.max.y));

    if state.preview_loaded.is_none() && job.loading.is_none() {
        egui::Area::new("empty_hint".into())
            .fixed_pos(viewport.center() - egui::vec2(170.0, 20.0))
            .interactable(false)
            .show(&ctx, |ui| {
                ui.label(egui::RichText::new("Pick a car on the left to preview it").size(18.0).color(DIM));
            });
    }
    if view.hints {
        egui::Area::new("controls_hint".into())
            .fixed_pos(viewport.left_bottom() + egui::vec2(12.0, -12.0))
            .pivot(egui::Align2::LEFT_BOTTOM)
            .interactable(false)
            .show(&ctx, |ui| {
                egui::Frame::popup(ui.style()).fill(egui::Color32::from_black_alpha(170)).show(ui, |ui| {
                    egui::Grid::new("keys").spacing([14.0, 2.0]).show(ui, |ui| {
                        for (key, action) in [
                            ("W / S", "throttle / brake, reverse"),
                            ("A / D", "steer"),
                            ("Space", "handbrake (+W revs in neutral)"),
                            ("R", "reset the car"),
                            ("1 2 3 4", "left door, right door, hood, trunk"),
                            ("L", "headlights"),
                            ("Mouse", "left orbit, right pan, wheel zoom"),
                            ("F / V", "frame the car / next shot"),
                            ("C / T", "chase camera / turntable"),
                            ("↑ / ↓", "previous / next car"),
                            ("H", "hide this"),
                        ] {
                            ui.label(egui::RichText::new(key).strong().monospace());
                            ui.label(action);
                            ui.end_row();
                        }
                    });
                });
            });
    }
    if state.preview_loaded.is_some() {
        egui::Area::new("hud".into())
            .fixed_pos(viewport.right_bottom() + egui::vec2(-12.0, -12.0))
            .pivot(egui::Align2::RIGHT_BOTTOM)
            .interactable(false)
            .show(&ctx, |ui| {
                egui::Frame::popup(ui.style()).fill(egui::Color32::from_black_alpha(150)).show(ui, |ui| {
                    let sim = &car.sim;
                    let gear = match sim.gear {
                        0 => "N".to_string(),
                        g if g < 0 => "R".to_string(),
                        g => g.to_string(),
                    };
                    ui.label(egui::RichText::new(format!("{:>3.0} km/h", sim.speed.abs() * 3.6)).size(22.0).monospace().strong());
                    ui.label(egui::RichText::new(format!("{gear}   {:>5.0} rpm", sim.rpm)).monospace());
                    let fraction = (sim.rpm / sim.spec.redline.max(1.0)).clamp(0.0, 1.0);
                    let color = if fraction > 0.92 { RED } else { ACCENT };
                    ui.add(egui::ProgressBar::new(fraction).desired_width(150.0).desired_height(5.0).fill(color));
                });
            });
    }

    if view.settings_open {
        let response = egui::Modal::new("settings".into()).show(&ctx, |ui| {
            settings(ui, &mut state);
            ui.add_space(8.0);
            ui.button("Close").clicked()
        });
        if response.inner || response.should_close() {
            view.settings_open = false;
        }
    }

    // Keyboard and mouse belong to the 3D view unless egui is using them.
    focus.keyboard = typing;
    focus.pointer = ctx.egui_is_using_pointer()
        || ctx.pointer_hover_pos().is_some_and(|p| {
            !viewport.contains(p) || ctx.layer_id_at(p).is_some_and(|l| l.order != egui::Order::Background && l.id != egui::Id::new("controls_hint") && l.id != egui::Id::new("hud"))
        })
        || view.settings_open;
    Ok(())
}

fn library_rows(state: &AppState, filter: Filter) -> Vec<Row> {
    let needle = state.filter.to_ascii_lowercase();
    let basket: BTreeSet<&String> = state.config.selected_cars.iter().collect();
    let mut rows: Vec<Row> = state
        .cars
        .iter()
        .filter(|c| c.name.contains('_'))
        .map(|c| Row {
            display: names::display(&c.name),
            maker: names::maker(&c.name),
            name: c.name.clone(),
            size_mb: c.size_bytes as f64 / 1_048_576.0,
            extracted: state.extracted.contains(&c.name),
        })
        .filter(|r| {
            needle.is_empty() || r.name.to_ascii_lowercase().contains(&needle) || r.display.to_ascii_lowercase().contains(&needle)
        })
        .filter(|r| match filter {
            Filter::All => true,
            Filter::Extracted => r.extracted,
            Filter::InPack => basket.contains(&r.name),
        })
        .collect();
    rows.sort_by(|a, b| (&a.maker, &a.display).cmp(&(&b.maker, &b.display)));
    rows
}

fn library(ui: &mut egui::Ui, state: &mut AppState, view: &mut UiState, rows: &[Row], loading: Option<&str>) {
    ui.add_space(4.0);
    ui.add(egui::TextEdit::singleline(&mut state.filter).hint_text("Search cars…").desired_width(f32::INFINITY));
    ui.horizontal(|ui| {
        ui.selectable_value(&mut view.filter, Filter::All, "All");
        ui.selectable_value(&mut view.filter, Filter::Extracted, "Extracted");
        ui.selectable_value(&mut view.filter, Filter::InPack, format!("In pack ({})", state.config.selected_cars.len()));
    });
    if state.install.is_none() {
        ui.colored_label(RED, "Game folder not set");
        if ui.button("Choose the game folder…").clicked() {
            view.settings_open = true;
        }
    }
    ui.separator();
    let mut basket: BTreeSet<String> = state.config.selected_cars.iter().cloned().collect();
    let highlighted = view.pending.as_ref().map(|(n, _)| n.clone());
    let scroll_to = view.scroll_to.take();
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        let mut maker = "";
        for row in rows {
            if row.maker != maker {
                maker = &row.maker;
                ui.add_space(4.0);
                ui.label(egui::RichText::new(maker).small().strong().color(DIM));
            }
            let previewing = state.preview_loaded.as_deref() == Some(row.name.as_str());
            let is_loading = loading == Some(row.name.as_str());
            let selected = previewing || is_loading || highlighted.as_deref() == Some(row.name.as_str());
            ui.horizontal(|ui| {
                let mut in_pack = basket.contains(&row.name);
                if ui.checkbox(&mut in_pack, "").on_hover_text("Include in the export pack").changed() {
                    if in_pack {
                        basket.insert(row.name.clone());
                    } else {
                        basket.remove(&row.name);
                    }
                }
                let (shape, color, tip) = if is_loading {
                    (Status::Loading, ACCENT, "Loading")
                } else if previewing {
                    (Status::Previewing, ACCENT, "In the preview")
                } else if row.extracted {
                    (Status::Extracted, GREEN, "Extracted to the workspace")
                } else {
                    (Status::New, DIM, "Not extracted yet")
                };
                status_icon(ui, shape, color).on_hover_text(tip);
                let label = ui
                    .add(egui::Button::selectable(selected, &row.display).truncate())
                    .on_hover_text(format!("{}\n{:.0} MB", row.name, row.size_mb));
                if label.clicked() {
                    view.pending = None;
                    state.preview_request = Some(row.name.clone());
                }
                if scroll_to.as_deref() == Some(row.name.as_str()) {
                    label.scroll_to_me(Some(egui::Align::Center));
                }
            });
        }
        if rows.is_empty() {
            ui.label(egui::RichText::new("No cars match").color(DIM));
        }
    });
    let basket: Vec<String> = basket.into_iter().collect();
    if basket != state.config.selected_cars {
        state.config.selected_cars = basket;
        state.persist();
    }
}

#[derive(Clone, Copy)]
enum Status {
    New,
    Extracted,
    Previewing,
    Loading,
}

/// A small painted status mark; the default fonts lack most symbol glyphs.
fn status_icon(ui: &mut egui::Ui, status: Status, color: egui::Color32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
    let painter = ui.painter();
    let c = rect.center();
    match status {
        Status::New => {
            painter.circle_stroke(c, 4.0, egui::Stroke::new(1.2, color));
        }
        Status::Extracted => {
            painter.circle_filled(c, 4.0, color);
        }
        Status::Previewing => {
            let points = vec![c + egui::vec2(-3.5, -4.5), c + egui::vec2(5.0, 0.0), c + egui::vec2(-3.5, 4.5)];
            painter.add(egui::Shape::convex_polygon(points, color, egui::Stroke::NONE));
        }
        Status::Loading => {
            let t = ui.input(|i| i.time) as f32 * 6.0;
            painter.circle_stroke(c, 4.0, egui::Stroke::new(1.0, DIM));
            painter.circle_filled(c + egui::vec2(t.cos(), t.sin()) * 4.0, 1.8, color);
            ui.ctx().request_repaint();
        }
    }
    response
}

#[allow(clippy::too_many_arguments)]
fn car_tab(
    ui: &mut egui::Ui,
    state: &AppState,
    job: &PreviewJob,
    rig: &mut CameraRig,
    loaded: &LoadedCar,
    car: &mut Car,
    anim: &mut PartAnim,
    sounds: &mut PanelSounds,
) {
    let Some(name) = &state.preview_loaded else {
        ui.label(egui::RichText::new("No car in the preview.").color(DIM));
        return;
    };
    ui.heading(names::display(name));
    ui.label(egui::RichText::new(name).monospace().color(DIM));
    ui.add_space(6.0);
    egui::Grid::new("car_stats").num_columns(2).spacing([16.0, 3.0]).show(ui, |ui| {
        if let Some(lod) = state.preview_lod {
            ui.label("LOD");
            ui.label(lod.to_string());
            ui.end_row();
        }
        if let Some((meshes, triangles, materials)) = state.preview_stats {
            ui.label("Meshes");
            ui.label(meshes.to_string());
            ui.end_row();
            ui.label("Triangles");
            ui.label(format!("{triangles}"));
            ui.end_row();
            ui.label("Materials");
            ui.label(materials.to_string());
            ui.end_row();
        }
        if let Some((min, max)) = loaded.bounds {
            let size = max - min;
            ui.label("Size");
            ui.label(format!("{:.2} × {:.2} × {:.2} m", size.z, size.x, size.y));
            ui.end_row();
        }
        ui.label("Wheelbase");
        ui.label(format!("{:.2} m", car.sim.spec.wheelbase));
        ui.end_row();
        if let Some(r) = state.preview_wheel_radius {
            ui.label("Wheel radius");
            ui.label(format!("{:.3} m", r));
            ui.end_row();
        }
        if !job.timings.is_empty() {
            ui.label("Load");
            ui.label(&job.timings);
            ui.end_row();
        }
    });

    ui.add_space(8.0);
    ui.label(egui::RichText::new("Camera").strong());
    ui.horizontal_wrapped(|ui| {
        for shot in Shot::ALL {
            if ui.button(shot.label()).clicked() {
                rig.shot(shot, loaded);
            }
        }
    });

    ui.add_space(8.0);
    ui.label(egui::RichText::new("Panels").strong());
    ui.horizontal_wrapped(|ui| {
        let names = [("Left door", "AV_DOOROPEN_L", "AV_DOORCLOSE_L"), ("Right door", "AV_DOOROPEN_R", "AV_DOORCLOSE_R"), ("Hood", "AV_HOODOPEN", "AV_HOODCLOSE"), ("Trunk", "AV_TRUNKOPEN", "AV_TRUNKCLOSE")];
        for (i, (label, open, close)) in names.into_iter().enumerate() {
            if ui.toggle_value(&mut anim.targets[i], label).changed() {
                sounds.0.push(if anim.targets[i] { open } else { close });
            }
        }
    });
    ui.add_space(8.0);
    if ui.button("Reset the car to the start").on_hover_text("R").clicked() {
        car.reset();
    }

    if !state.preview_warnings.is_empty() {
        ui.add_space(8.0);
        egui::CollapsingHeader::new(format!("Asset warnings ({})", state.preview_warnings.len())).show(ui, |ui| {
            for w in &state.preview_warnings {
                ui.label(egui::RichText::new(w).small());
            }
        });
    }
}

fn lighting_tab(ui: &mut egui::Ui, scene: &mut SceneSettings, lights: &mut CarLights) {
    ui.label(egui::RichText::new("Environment").strong());
    ui.horizontal(|ui| {
        for env in Environment::ALL {
            ui.selectable_value(&mut scene.environment, env, env.label());
        }
    });
    ui.checkbox(&mut scene.bloom, "Bloom");
    ui.checkbox(&mut scene.ambient_occlusion, "Ambient occlusion");
    ui.add_space(8.0);
    ui.label(egui::RichText::new("Car lamps").strong());
    ui.checkbox(&mut lights.headlights, "Headlights (L)");
    ui.checkbox(&mut lights.running, "Running and tail lights");
    ui.checkbox(&mut lights.inspect_brakes, "Brake lights");
    ui.label(egui::RichText::new("Brake lights also come on while braking.").small().color(DIM));
}

fn audio_tab(ui: &mut egui::Ui, audio: &mut EngineAudio, car: &Car, has_car: bool) {
    if !has_car {
        ui.label(egui::RichText::new("No car in the preview.").color(DIM));
        return;
    }
    let detail = audio.detail.clone();
    ui.label(&audio.status).on_hover_text(if detail.is_empty() { "—".into() } else { detail.clone() });
    if audio.handle.is_none() {
        if !detail.is_empty() {
            ui.colored_label(RED, detail);
        }
        return;
    }
    if !audio.complete() {
        ui.colored_label(RED, "Driving audio is incomplete for this car.");
    }
    ui.horizontal(|ui| {
        ui.checkbox(&mut audio.enabled, "Sound");
        ui.add(egui::Slider::new(&mut audio.master, 0.0..=1.5).text("Volume").show_value(false));
    });
    ui.add_space(6.0);
    let names = audio.handle.as_ref().map(|h| h.layer_names.clone()).unwrap_or_default();
    egui::Grid::new("layers").num_columns(4).spacing([8.0, 4.0]).show(ui, |ui| {
        for (i, name) in names.iter().enumerate() {
            let bit = 1u32 << i;
            let mut muted = audio.muted & bit != 0;
            let mut solo = audio.solo == Some(i);
            ui.label(name);
            let level = audio.meters.layers.get(i).copied().unwrap_or(0.0);
            // -48 dB .. 0 dB.
            let fraction = ((20.0 * level.max(1e-5).log10() + 48.0) / 48.0).clamp(0.0, 1.0);
            ui.add(egui::ProgressBar::new(fraction).desired_width(110.0).desired_height(8.0));
            if ui.toggle_value(&mut muted, "M").on_hover_text("Mute").changed() {
                audio.muted ^= bit;
            }
            if ui.toggle_value(&mut solo, "S").on_hover_text("Solo").changed() {
                audio.solo = if solo { Some(i) } else { None };
            }
            ui.end_row();
        }
    });
    let out = audio.meters.output;
    ui.label(egui::RichText::new(format!("Output peak {:.1} dB", 20.0 * out.max(1e-5).log10())).small().color(DIM));

    ui.add_space(6.0);
    let sim = &car.sim;
    egui::Grid::new("engine_state").num_columns(2).spacing([16.0, 2.0]).show(ui, |ui| {
        ui.label("Engine");
        ui.label(format!("{:.0} rpm, load {:.0} %", sim.rpm, sim.load * 100.0));
        ui.end_row();
        ui.label("Gear");
        ui.label(match sim.gear {
            0 => "N".into(),
            g if g < 0 => "R".into(),
            g => format!("{g} of {}", sim.spec.forward.len()),
        });
        ui.end_row();
        if sim.spec.turbo {
            ui.label("Boost");
            ui.label(format!("{:.0} %", sim.boost * 100.0));
            ui.end_row();
        }
        ui.label("Idle / redline");
        ui.label(format!("{:.0} / {:.0} rpm", sim.spec.idle, sim.spec.redline));
        ui.end_row();
    });

    ui.add_space(8.0);
    ui.label(egui::RichText::new("Offline check").strong());
    ui.label(
        egui::RichText::new("Renders a scripted test drive and an RPM sweep to WAV with a spectrogram, and checks for clicks, dips and clipping.")
            .small()
            .color(DIM),
    );
    if ui.add_enabled(!audio.rendering, egui::Button::new(if audio.rendering { "Rendering…" } else { "Render test drive" })).clicked() {
        audio.render_requested = true;
    }
    for line in &audio.report {
        let color = if line.contains("CHECK") || line.starts_with("Render failed") { RED } else { ui.visuals().text_color() };
        ui.label(egui::RichText::new(line).small().color(color));
    }
}

fn export_tab(ui: &mut egui::Ui, state: &mut AppState, pack: &mut PackExport) {
    let basket = state.config.selected_cars.clone();
    ui.label(egui::RichText::new(format!("Export pack ({} cars)", basket.len())).strong());
    if basket.is_empty() {
        ui.label(egui::RichText::new("Tick cars in the library to add them.").color(DIM));
    }
    let mut remove = None;
    for name in &basket {
        ui.horizontal(|ui| {
            if ui.small_button("✕").on_hover_text("Remove from the pack").clicked() {
                remove = Some(name.clone());
            }
            ui.label(names::display(name)).on_hover_text(name);
        });
    }
    if let Some(name) = remove {
        state.config.selected_cars.retain(|c| *c != name);
        state.persist();
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui.add_enabled(!basket.is_empty(), egui::Button::new("Extract only")).on_hover_text("Unpack these cars into the workspace without building a pack").clicked() {
            state.extract_request = basket.clone();
        }
        if ui.add_enabled(!basket.is_empty(), egui::Button::new("Clear")).clicked() {
            state.config.selected_cars.clear();
            state.persist();
        }
    });
    ui.add_space(6.0);
    let (install, config) = (state.install.clone(), state.config.clone());
    pack.show(ui, install.as_ref(), &config);
}

fn settings(ui: &mut egui::Ui, state: &mut AppState) {
    ui.heading("Settings");
    ui.add_space(6.0);
    ui.label(egui::RichText::new("Forza Horizon 6 folder").strong());
    let current = state.config.game_dir.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "(not set)".into());
    ui.label(egui::RichText::new(current).monospace());
    if state.install.is_none() {
        ui.colored_label(RED, "The game folder is not set or not valid. The extractor only reads from it.");
    }
    if ui.button("Browse…").clicked() {
        if let Some(folder) = rfd::FileDialog::new().set_title("Select the Forza Horizon 6 folder").pick_folder() {
            match GameInstall::from_path(&folder) {
                Ok(inst) => {
                    state.config.game_dir = Some(inst.root().to_path_buf());
                    state.install = Some(inst);
                    state.persist();
                    state.rescan();
                }
                Err(e) => state.status = format!("Invalid folder: {e}"),
            }
        }
    }
    ui.add_space(8.0);
    ui.label(egui::RichText::new("Workspace").strong());
    ui.label(egui::RichText::new(state.config.workspace().display().to_string()).monospace());
    ui.label(egui::RichText::new("Extracted cars, the preview cache and exports go here.").small().color(DIM));
}
