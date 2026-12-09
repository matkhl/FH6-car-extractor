# FH6 Car Extractor

A private, reliable pipeline that extracts reusable car assets from **Forza Horizon 6** and
converts them into combinable, interactive-3D-previewable packages.

## Goal

For a game the owner owns, pull each car's **model, animations, textures, materials and
sounds** out of the shipped data, convert them into open formats, and make them:

- **Reusable** — clean, named, self-contained assets (no dependency on the game runtime).
- **Combinable** — parts, upgrades, liveries and shared libraries can be mixed into new cars.
- **Previewable** — an interactive 3D viewer to inspect and assemble extracted cars.

## Scope

| Stage | In | Out |
|---|---|---|
| Locate | Steam install of FH6 | game root path |
| Unpack | `media/Cars/*.zip`, `_library`, `Audio` | loose game files |
| Parse | `carbin`, `modelbin`, `swatchbin`, `materialbin`, `skeld`/`clipd`, FMOD banks | structured data |
| Convert | internal formats | glTF/GLB, DDS/KTX2, WAV/OGG |
| Compose | carbin part tree + shared libraries | assembled car scenes |
| Preview | GLB packages | interactive 3D viewer |

## Constraints

- **Private / personal use only.** No redistribution of extracted game content.
- Read-only against the installation; never modify the game.
- Offline; no interaction with online services.
- Correctness over coverage: an asset that does not parse cleanly is reported, not guessed.

## Documents

- [`docs/research.md`](docs/research.md) — what was found: install layout, formats, prior art, tooling.
- [`docs/plan.md`](docs/plan.md) — proposed architecture, phases and open questions.
- [`docs/status.md`](docs/status.md) — what is implemented and verified so far.

## Preview and export

Build the release app into `bin\`, then start `bin\FH6-Car-Extractor.exe` from
Explorer or a terminal. The script also copies the `export_mod_pack.exe` command-line exporter.

```powershell
.\build.ps1
```

During development, launch the preview with a specific car and road LOD.

```powershell
cargo run -p fh6-app -- --preview FOR_MustangGT390FE_68 --lod 1
```

Pick a car in the library on the left to preview it. **↑** and **↓** move through
the list, and the highlighted car loads when you pause. The checkbox on each row
adds the car to the export pack. The inspector on the right has **Car**,
**Lighting**, **Audio** and **Export** tabs. The game folder is under **Settings**.
**H** shows or hides the controls.

Cars load in the background. The preview caches each GLB at
`<workspace>/assets/cars/<car>/lod<N>-<build>.glb`, so loading the same car again
with the same exporter build takes well under a second. For a standalone export from an
extracted car directory, use
`cargo run -p fh6-core --example export_glb -- <car-dir> <out.glb> [lod]`.
Omit the LOD for showroom detail.

The preview also accepts `--env day|dusk|night|studio` and `--screenshot <png>`. With
`--screenshot` it saves one image once the car has loaded, then exits.
`--resize <W>x<H>` resizes the window first, to check the layout.

### Export selected cars for a mod

Tick the cars in the library, open the **Export** tab, click **Export mod pack**,
and choose a parent folder. The app creates a new `FH6-car-pack` directory and
shows progress while you continue using the preview. You can also give the
exporter a new folder name and explicit car IDs on the command line.

```powershell
cargo run --offline -p fh6-core --bin export_mod_pack -- "D:\ModWork\NSX-and-GT3-RS" ACU_NSXTypeS_22 POR_911GT3RS_23
```

Omit the IDs to use the preview's saved selection. `--glb` also writes one
self-contained GLB per car. `--source-zip` also copies each car's original game
archive. Both are off by default. Give the mod author the whole folder.

Open `manifest.json` to find each vehicle's `car.json`. The manifest records:

- `exporter`: the exporter version and build.
- `preflight`: whether the driving-audio reader was installed, and which cars
  lack playable engine loops.
- `options`: the options used.

`schema/` in the pack holds JSON schemas for the manifest, `car.json` and
`engine.json`. Each warning in `car.json` has a `code`, a `severity` and a
`message`.

| Asset | Where to start |
|---|---|
| Editable geometry and materials | Import one `cars/<id>/models/*.gltf` at a time. Normal-mapped draws carry the game's own tangents (MikkTSpace convention), so normal maps shade as authored without regenerating tangents. Each authored stock detail level has its own model. Keep the sibling binary buffer and the shared `textures/` folder beside it. |
| Assembly and lights | `cars/<id>/assembly.json` describes the car-space axes, seats, attachment matrices, wheel pivots, tire fitment and light projectors. Beam mask paths are relative to that file. |
| Quick viewing | `cars/<id>/models/<id>.glb`, when exported with `--glb`, opens in any glTF viewer. |
| Source artwork and animation | `shared/visual/` contains resolved shared material, shader, texture and tire sources for the exported models. `cars/<id>/source.zip` preserves the full local car archive when exported with `--source-zip`. |
| Startup and effects | `audio.startup_wavs` in `car.json` links to the configured starter recordings when available. `audio.sources` links event roles to the original banks, XML and decoded PCM WAV indexes. Shared sources are stored once per pack. |
| Running engine | `cars/<id>/engine.json` is what the preview plays. It lists each layer's control input, volume curves and loops by band and RPM, the one-shot pools by role, gearing, idle and redline. Every loop holds a whole number of engine cycles (`cycles`), so a player can lock all loops of a layer to one engine phase. `audio.driving_wavs` in `car.json` still links the raw WAVs by channel and RPM. |

On a new Windows machine, install the offline driving-audio reader once using
PowerShell and .NET SDK 8 or later. Setup downloads pinned archive-reader
components and checks their SHA-256 hashes. The preview and exporter use the
installed reader automatically. Car data stays local.

```powershell
.\tools\setup_audio_extractor.ps1
```

The decoder also accepts matching `FH6_AUDIO_KEYS` or original unpacked members
at `FH6_ENGINE_AUDIO_DIR/<archive stem>/<member path>`. It checks the source
size and CRC before WAV conversion. Each sound index records the selected cars
using that source. Each car manifest records the XML assignments. Equipment
and animation events help narrow shared templates to sounds used by that car.
Unconfirmed options appear in `omitted_roles`. A zero `peak_pcm16` marks a
digitally silent source recording.

To supply stock induction, gearing and redline from an existing game database
dump, run the following command. Without a catalog the exporter omits unconfirmed
boost equipment and the preview uses approximate gearing.

```powershell
python tools/import_audio_equipment.py <fh6_db.sqlite> <workspace>
```

The preview plays the starter, then runs one engine synth on the audio thread.
Each layer's loops play phase-locked at the current RPM and are aligned on their
waveforms, so neighbouring recordings do not cancel as they crossfade. A small
vehicle model drives the synth with the car's gearing. It provides clutch slip,
limiter cuts, upshifts and blipped downshifts, engine braking and turbo boost.
The car's own one-shots play for gear changes, the limiter, lift-off pops,
blow-off, and the doors, hood and trunk. The **Audio** tab shows a level meter
for each layer, with mute and solo, and warns in red when a car lacks driving audio.

**Render test drive** in the **Audio** tab, or the following command, renders the
same synth offline. It writes a scripted drive and an RPM sweep to WAV with a
spectrogram under `<workspace>/exports/audio-checks/`. It also writes a report
that checks for clicks, clipping and uneven crossfades.

```powershell
cargo run --release -p fh6-app -- --render-audio POR_911GT3RS_23
```

An Arma 3 author can use this folder for model conversion, material setup, audio
mixing, vehicle configuration and in-game testing. Authored Mojo animation clips
are preserved in the source archive. Their motion still needs conversion.

### Preview lighting

Press **L** to switch on the headlights and running lights. Braking lights the
stop lamps. Use the checkboxes in the **Lighting** tab to inspect each circuit
on its own. The toolbar switches between **Day**, **Dusk** and **Night** on the road
and a **Studio** with a turntable floor. Bloom and ambient occlusion can be
turned off in the **Lighting** tab. Standalone GLBs open
with the lamps off. Their controlled materials carry emission maps and
`extras.lampChannels` with linear color and weights for each circuit.

### Stock tires

The exporter uses the stock rim placements in the carbin and loads the matching tire
model from `media/Cars/_library/scene/tires`. An existing FH6 SQLite dump supplies
the front and rear widths, aspect ratios, rim diameters, track widths and compound.
Import those values once per game data update using Python 3.

```powershell
python tools/import_wheel_fitments.py <fh6_db.sqlite> <workspace>
```

The importer opens the database read-only and writes `wheel-fitments.json` beside
the workspace's `cars` directory. When exporting a loose car elsewhere, set
`FH6_WHEEL_FITMENTS` to that catalog's full path. The preview reports when it needs
fallback dimensions or geometry.

## Status

Stock car assembly, shared surface textures, ambient occlusion, animated wheels and
manufacturer body colors work in the exporter and preview. Coverage and remaining
shader and animation work are tracked in [the implementation status](docs/status.md).
