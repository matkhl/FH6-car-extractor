use super::*;
use bevy::audio::{Decodable, Source};

fn voice(band: Band, rpm: f32, previous: Option<f32>, next: Option<f32>) -> Voice {
    Voice {
        band,
        rpm,
        previous,
        next,
        idle_end: Some(1200.),
        gain: 1.,
        level: 0.,
        levels: Arc::new(Levels::default()),
    }
}

#[test]
fn crossfades_idle_load_coast_and_adjacent_recorded_bands() {
    let mut d = Driver {
        idle: 800.,
        redline: 8000.,
        rpm: 800.,
        ..default()
    };
    let idle = voice(Band::Idle, 800., None, None);
    let low = voice(Band::Acceleration, 2000., None, Some(3000.));
    let high = voice(Band::Acceleration, 3000., Some(2000.), None);
    let mut coast = voice(Band::Deceleration, 2200., None, None);
    assert_eq!((idle.weight(&d), coast.weight(&d)), (1., 0.));
    d.rpm = 2500.;
    d.speed = 7.;
    d.load = 1.;
    assert_eq!(
        (low.weight(&d), high.weight(&d), coast.weight(&d)),
        (0.5, 0.5, 0.)
    );
    d.load = 0.;
    assert_eq!(
        (low.weight(&d), high.weight(&d), coast.weight(&d)),
        (0., 0., 1.)
    );
    coast.idle_end = None;
    d.speed = 0.;
    assert_eq!(coast.weight(&d), 0.); // A bank without idle stays quiet at rest.
}

#[test]
fn gearing_uses_wheel_speed_and_returns_to_idle_after_braking() {
    let mut d = Driver {
        idle: 800.,
        redline: 9000.,
        rpm: 800.,
        radius: 0.34,
        tuning: Tuning {
            forward: vec![16., 10.],
            reverse: Some(14.),
            shift_seconds: 0.08,
            ..default()
        },
        ..default()
    };
    for _ in 0..60 {
        d.advance(1. / 60., 25., true);
    }
    assert_eq!(d.gear, 1);
    assert!((d.rpm - 25. * 60. * 10. / (std::f32::consts::TAU * 0.34)).abs() < 2.);
    for _ in 0..120 {
        d.advance(1. / 60., 0., false);
    }
    assert_eq!(d.gear, 0);
    assert!((d.rpm - 800.).abs() < 0.1 && d.load < 0.001);
}

#[test]
#[ignore = "requires installed FH6 car archives and the local driving audio reader"]
fn stock_preview_reads_playable_idle_and_both_load_states() {
    let mut cfg = fh6_core::Config::load_default().unwrap();
    let install = cfg
        .game_dir
        .as_ref()
        .and_then(|p| GameInstall::from_path(p).ok())
        .or_else(GameInstall::locate)
        .unwrap();
    cfg.game_dir = Some(install.root().to_owned());
    for id in ["ACU_NSXTypeS_22", "POR_911GT3RS_23"] {
        let data = recordings(&install, &cfg.workspace(), id).unwrap();
        assert!(data.startup.is_some());
        assert_eq!(data.layers.len(), 3);
        for layer in &data.layers {
            for band in [Band::Idle, Band::Acceleration, Band::Deceleration] {
                let clip = layer.clips.iter().find(|c| c.band == band).unwrap();
                let mut decoder = clip.wav.decoder();
                assert!(decoder.next().is_some(), "{id} {} {band:?}", layer.name);
                if layer.name != "Intake" || band == Band::Acceleration {
                    assert!(
                        decoder.any(|sample| sample.abs() > 0.0001),
                        "{id} {} {band:?}",
                        layer.name
                    );
                }
            }
            println!(
                "{id} {}: {} RPM loops, master gain {:.3}",
                layer.name,
                layer.clips.len(),
                layer.levels.master
            );
        }
    }
}

/// Exercise the preview's normal loader, driver, RPM mix and actual Bevy sinks
/// against a memory audio device. This also runs on hosts without speakers.
#[test]
#[ignore = "requires installed 2023 Porsche GT3 RS recordings"]
fn render_stock_preview_through_idle_acceleration_and_coast() {
    let mut cfg = fh6_core::Config::load_default().unwrap();
    let install = cfg
        .game_dir
        .as_ref()
        .and_then(|p| GameInstall::from_path(p).ok())
        .or_else(GameInstall::locate)
        .unwrap();
    cfg.game_dir = Some(install.root().to_owned());
    let state = AppState {
        config: cfg,
        config_path: Default::default(),
        install: Some(install),
        cars: vec![],
        filter: String::new(),
        status: String::new(),
        preview_loaded: Some("POR_911GT3RS_23".into()),
        preview_wheel_radius: Some(0.35),
        preview_warnings: vec![],
        preview_request: None,
        extract_request: vec![],
        lod: 0,
        extracted: Default::default(),
        only_extracted: false,
    };
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .insert_resource(state)
        .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
            Duration::from_secs_f64(1. / 60.),
        ))
        .init_resource::<Assets<AudioSource>>()
        .init_resource::<CarMotion>()
        .init_resource::<ButtonInput<KeyCode>>()
        .add_plugins(super::install)
        .add_systems(Update, super::super::drive_car);
    app.world_mut()
        .spawn((super::super::CarRoot, Transform::default()));
    let limit = std::time::Instant::now() + Duration::from_secs(60);
    while app.world().resource::<PreviewAudio>().root.is_none() {
        app.update();
        assert!(
            std::time::Instant::now() < limit,
            "{}",
            app.world().resource::<PreviewAudio>().status
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let (device, mut samples) =
        rodio::mixer::mixer(1.try_into().unwrap(), 48000.try_into().unwrap());
    let world = app.world_mut();
    let players = world
        .query::<(Entity, &AudioPlayer, &PlaybackSettings)>()
        .iter(world)
        .map(|(e, p, s)| (e, p.0.clone(), *s))
        .collect::<Vec<_>>();
    for (entity, handle, settings) in players {
        let player = rodio::Player::connect_new(&device);
        let decoder = world
            .resource::<Assets<AudioSource>>()
            .get(&handle)
            .unwrap()
            .decoder();
        if settings.paused {
            player.pause();
        }
        player.set_volume(settings.volume.to_linear());
        match settings.mode {
            bevy::audio::PlaybackMode::Loop => {
                if let (Some(start), Some(duration)) = (settings.start_position, settings.duration)
                {
                    player.append(
                        decoder
                            .skip_duration(start)
                            .take_duration(duration)
                            .repeat_infinite(),
                    );
                } else {
                    player.append(decoder.repeat_infinite());
                }
            }
            _ => player.append(decoder),
        }
        world.entity_mut(entity).insert(AudioSink::new(player));
    }
    let mut capture = Vec::new();
    for (band, powered, frames) in [
        (Band::Idle, false, 180),
        (Band::Acceleration, true, 240),
        (Band::Deceleration, false, 90),
    ] {
        let buttons = &mut *app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        if powered {
            buttons.press(KeyCode::KeyW)
        } else {
            buttons.release(KeyCode::KeyW)
        }
        for _ in 0..frames {
            app.update();
            capture.extend(samples.by_ref().take(800));
        }
        let world = app.world_mut();
        assert!(
            world
                .query::<(&Voice, &AudioSink)>()
                .iter(world)
                .any(|(v, s)| v.band == band && s.volume().to_linear() > 0.05 && !s.is_paused()),
            "{band:?} was silent"
        );
        let rms = (capture[capture.len() - 24000..]
            .iter()
            .map(|x| x * x)
            .sum::<f32>()
            / 24000.)
            .sqrt();
        assert!(rms > 0.001 && rms < 1., "{band:?} RMS {rms}");
        println!(
            "{band:?}: {:.0} RPM, {:.1} dBFS",
            world.resource::<PreviewAudio>().driver.rpm,
            20. * rms.log10()
        );
    }
    assert!(capture.iter().all(|v| v.is_finite() && v.abs() < 1.));
    if let Some(path) = std::env::var_os("FH6_PREVIEW_WAV") {
        let out = std::fs::File::create_new(path).unwrap();
        let mut writer = hound::WavWriter::new(
            std::io::BufWriter::new(out),
            hound::WavSpec {
                channels: 1,
                sample_rate: 48000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for value in capture {
            writer
                .write_sample((value * 32767.).round() as i16)
                .unwrap();
        }
        writer.finalize().unwrap();
    }
}

