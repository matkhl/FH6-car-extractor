# Development Plan: FH6 Car Extractor (Rust)

## Product

A single Rust desktop application that:

1. Lets the user **select and persist** the game folder.
2. Lists the cars in the installation and lets the user **select which cars to extract**
   (and remembers the selection).
3. **Extracts** the selected cars into a private workspace.
4. Lets the user **pick an extracted car for preview**.
5. Previews it in 3D: **WASD drives** the car on a fictional edge-fading plate/road,
   with **engine sound and animations**; other animations (doors, hood, trunk, ...) are
   bound to extra keys.
6. Exports reusable, combinable assets (glTF/GLB + textures + audio).

## Stack

| Concern | Choice | Rationale |
|---|---|---|
| Language | Rust (1.100 MSVC) | required by user |
| App / 3D / animation / audio | **Bevy 0.20** | 3D renderer, glTF with animations, audio, input in one |
| In-app UI | **bevy_egui** | file dialogs, car pickers, settings |
| Native file dialog | **rfd** | select game folder / car |
| Zip archive | `zip` | PKWARE incl. Zip64 |
| glTF output | `gltf` + `image` | full control of extras/animations |
| Persistence | `serde` + `serde_json` | config + selections |
| Image decode | `image` / DDS crate | swatchbin textures |
| Audio decode | `vgmstream-cli`, `ffmpeg` (external) | FMOD FSB banks |

Parsing is our own code in `fh6-core` (Grub bundles, modelbin, swatchbin, materialbin),
guided by public format documentation; no game data is ever redistributed.

## Workspace layout

```
Car-Extractor/
  Cargo.toml            # workspace
  crates/
    fh6-core/           # library: locate, config, archive, formats, convert
    fh6-app/            # binary: Bevy + egui application
  docs/                 # research.md, plan.md
  assets/               # generated/derived assets for preview (git-ignored)
```

## Phases and acceptance criteria

### Phase 0 - Foundation  *[in progress]*
- Workspace builds (`cargo build`).
- `fh6-core`:
  - `GameInstall::locate()` auto-detect + explicit path; validates `forzahorizon6.exe`.
  - `Config` load/save JSON with `game_dir`, `workspace_dir`, `selected_cars`,
    `preview_car`.
  - `list_cars()` enumerates `media/Cars/*.zip`.
  - `extract_car()` unpacks a car zip into `workspace/cars/<car>/`, writes a manifest.
- Unit/integration tests for config round-trip, locate, list, extract.
- **Acceptance:** a test extracts one real car and every entry's size/CRC checks out.

### Phase 1 - Asset parsing (one car)
- Grub bundle reader (header, blob entries, metadata, data).
- `modelbin` -> `Model` IR: meshes, vertex layouts, vertex/index buffers,
  material-instance refs, bone names, draw group, LOD.
- `swatchbin` -> `Texture` IR: header, format, mips -> DDS.
- `materialbin` -> `Material` IR.
- **Acceptance:** parse one full car with zero errors; every blob accounted for;
  counts match the file's own declared counts.

### Phase 2 - Conversion to reusable assets
- glTF/GLB exporter: named nodes per part, LOD groups, draw-group extras,
  PBR materials, embedded textures (DDS/KTX2/PNG).
- **Acceptance:** exported GLB loads in Blender and in Bevy with correct part names,
  materials and textures.

### Phase 3 - Preview app MVP
- Bevy app window; egui panel: game folder, car list, extract, preview selection.
- Load a composed car GLB; free/orbit camera.
- Edge-fading plate/road; car drives with WASD (accel/brake/reverse/steer),
  wheels spin and steer procedurally.
- **Acceptance:** launch app, pick car, drive it on the plate.

### Phase 4 - Animations
- Parse FH6 `skeld`/`clipd` (Mojo) animation format (RE work; `.gr2` path for older data
  if present).
- Play clips in preview; bind keys: doors, hood, trunk, lights, ...
- Export animations into GLB.
- **Acceptance:** door/hood clips play on the correct bones via key bindings.

### Phase 5 - Audio
- Extract FMOD banks (FSB) and engine-synth data; decode to WAV/OGG.
- Engine loop pitched/volume-mixed by RPM; one-shots for door, horn, skid.
- **Acceptance:** accelerating changes engine pitch; door key triggers door sound.

### Phase 6 - Polish / scale
- All 705 cars; parallel extraction; per-car error report.
- Persist selections; searchable car list.
- Performance, packaging (`cargo build --release`), user docs.

## Risks / open questions

| Risk | Mitigation |
|---|---|
| FH6 animation format undocumented | Start with procedural wheel motion; RE `clipd` in Phase 4; single-car body is enough to preview |
| `carbin` v5 layout unknown | Compose from modelbin names first; add carbin assembly later |
| FMOD codec unknown | Use vgmstream/fsbext; fall back to synthesised engine tone |
| Bevy version churn | Pin exact version in `Cargo.toml` |
| Very long first Bevy build | One-time cost; use incremental builds |

## Conventions

- Read-only against the game install; never write into it.
- Private/personal use; extracted content is not redistributed.
- Every parser returns `Result` with context; no silent guesses.
- `assets/`, `workspace/` and extracted content are git-ignored.
