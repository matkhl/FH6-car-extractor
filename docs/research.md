# Research: extracting and converting FH6 car assets

Status: research pass, 2026-12-08. Facts marked `?` are unconfirmed.

## 1. Local installation

Found at:

```
D:\Programs\Steam\steamapps\common\ForzaHorizon6
```

- Steam AppID **2483190**, engine codename **"Forte"** (ForzaTech).
- `forzahorizon6.exe` — 184,380,376 bytes (~175 MB), x64 monolithic.
- Total install size measured: **159.8 GB**.
- Denuvo + custom memory-CRC anti-tamper are present (see sibling
  `FH6-INTEGRITY-PATCHER`), but **static asset extraction does not require touching the running
  process**.

### Asset layout

```
media/
  Cars/             705 car .zip bundles (20-70 MB each) + AnimResourceConfig.txt
    _library/       shared car materials / textures / paints
  Audio/
    FMODBanks/      *.bank and *.assets.bank (engine, exhaust, doors, ...)
    EngineSynth/    <engine>-Eng/Exh/Int .xml + .zip
    Cars/           car audio config
    ModularCars/    per-car -Engine.xml / -Model.xml
  _library/         Textures.zip (449 MB), Shaders.zip (165 MB), Materials.zip (8.4 MB)
  animation.zip, Cinematics.zip, ...
  ziphashseeds.xml  small XML (hash seeds per zip path)
  zipmanifest.xml   binary/opaque index of every zip (dirstart/dirsize/direntries)
```

`zipmanifest.xml` is not plain text in FH6 (older titles stored a plain-text line per zip).
It is not needed for extraction if we walk the zips directly.

### What one car zip contains

Measured on `SUB_WRXSTi_04.zip` (274 entries, 81.8 MB unpacked):

| Extension | Count | Meaning |
|---|---|---|
| `.modelbin` | 128 | meshes (Grub bundle) |
| `.swatchbin` | 112 | textures (Grub bundle) |
| `.xml` | 19 | metadata, locators, cinematics subtitles |
| `.bin` | 5 | lights, physics, colors, AO volume |
| `.carbin` | 1 | car model tree / parts / placements / LOD flags |
| `.avpins` | 1 | animation pins |
| `.skeld` | 1 | skeleton (animation) |
| `.clipd` | 1 | animation clips |
| `.xaml` | 1 | dashboard UI |
| `.txt`, `.html` | 3 | build number, build time, build report |

`NUL_Car_00.zip` additionally has `LiveryMasks/*.swatchbin` and `carscene_*.html`.

**Key practical finding:** in a random sample of 25 car zips (and the two inspected in full),
every entry was compression method **8 (DEFLATE)** or **0 (stored)**. No encryption on
`media/Cars/*.zip` on this install. They can be unpacked with standard `zipfile`.

## 2. Format layers

### 2.1 Outer archive (PKWARE zip)

- FH6 uses standard PKWARE zips (APPNOTE 6.3), including ZIP64.
- Methods seen: `0` stored, `8` raw DEFLATE, `22` encrypted.
- Method `22` is a small-block **Arxan TransformIT** container whose plaintext is raw
  DEFLATE. Encryption: AES-256-CBC blocks (0x200 or 0x20000), AES-CMAC per block/MAC,
  IV chain = HKDF-SHA256 of the previous IV with transport salt/info.
- For EngineSynth archives the extractor can use the offline reader installed by
  `tools/setup_audio_extractor.ps1`. Its source-verified WAVs and track tables
  have been checked against the archive directory. A local `forzatech-formats`
  keys file is another supported input.
- Across 9,076 media zips (build 25588841) 402,283 entries exist and 29,250 are encrypted.
  On `media/Cars` we saw none encrypted.

### 2.2 Inner container: the "Grub" bundle

Models, textures, materials and shaders are all `burG` bundles (`Grub` reversed; LE u32
`0x47727562`).

- Header: `burG`, u8 major, u8 minor, u16 blob count, u32 header size, u32 total size.
- 24-byte blob entries: 4-char tag (stored reversed), u8/u16 version, metadata count,
  metadata offset, data offset, size, unpacked size. Car blobs are uncompressed `?`.
- Metadata tags: `Id `, `Name`, `BBox`, `TRef`.
- Known blob tags: `Modl` (model header), `Mesh`, `VLay`/`ILay` (vertex/index layout),
  `VerB` (vertex buffer), `IndB` (index buffer), `MBuf` (morph), `Skin`, `ConB`
  (constant buffer), `Mrph` (morph targets), `Skel`, `MatI` (material instance).

### 2.3 `.carbin` (car model tree)

Version 5 on FH6. Holds the part tree, per-model placement matrix, bone name, LOD flags,
material-instance names with paint zones, and AO map references. It is the **assembly
manifest** that makes "combinable" possible: it names the parts and their materials.

### 2.4 `.modelbin` (meshes)

Grub bundle of `Modl`/`Mesh`/`VLay`/`VerB`/`IndB`/... Vertex attributes include position,
normal, tangent, UV, color, morph deltas and skin weights. Each mesh references a material
instance, a bone, an index range, a layout and buffers, plus a draw-group/render-pass flag
(exterior / cockpit / shadow / hood / windshield reflection).

### 2.5 `.swatchbin` (textures) and `.materialbin` / `.shaderbin`

- `swatchbin` = Grub-bundled texture (header + mip payloads; DDS/BC7-family blocks).
- `materialbin` = material definitions; `MatI` in the model points at instances.
- `shaderbin` = compiled shaders (DXIL/DXBC); shaders are shared in `_library/Shaders.zip`.

### 2.6 Animations

- FH6 car zips ship `Scene/animations/Mojo/skeleton.skeld` + `clip/carclips_*.clipd`
  (plus `MojoConfig.xml`). This is the **Mojo** animation system.
- Earlier titles used RAD **Granny** `.gr2` (skeleton, part clips, driver clips) driven by a
  `.gsf` state machine. FH6 animation format is **not yet documented** in public tools
  (`?`), and is listed as unresolved in `fh6-model-tools`' research status.
- `media/animation.zip` and `Cinematics.zip` hold shared animation data.

### 2.7 Audio

- `media/Audio/FMODBanks/*.bank` + `*.assets.bank` (FMOD FSB banks; many are 0-byte
  `.bank` sidecars with a real `.assets.bank`).
- `EngineSynth/<engine>-{Eng,Exh,Int}.zip` + `.xml` describe engine/exhaust/intake synth.
- Decoding: `vgmstream` reads FSB banks; `fsbext` / `fsb_aud_extr` split FSBs; FMOD Bank
  Tools rebuild them. Forza has historically used FMOD ADPCM/other codecs that need the
  right decoder.

## 3. Prior art and resources

### Model / texture extraction

| Project | Lang | Notes |
|---|---|---|
| [`noidex0/fh6-model-tools`](https://github.com/noidex0/fh6-model-tools) | Python | **FH6-specific.** Parses FH6 `burG` model/texture containers; exports meshes to GLB/OBJ, textures to DDS, some material/palette/lighting/AO data. Validated against 638 cars. Animation, carbin, physics and some material/UV semantics unresolved. PolyForm Noncommercial. |
| [`Kalmarv/forzatech-formats`](https://github.com/Kalmarv/forzatech-formats) | Rust | **FH6-specific reader library.** Decrypts the Arxan container, reads zips, Grub bundles, `modelbin`, `swatchbin`/`.pb`, `materialbin`, `shaderbin`, `minizip` tracks, game DB. Ships no keys. Best spec source. |
| [`Doliman100/ForzaTech-extraction-tools`](https://github.com/Doliman100/ForzaTech-extraction-tools) | Python (Blender) | `carbin_importer.py`, `modelbin_importer.py`. FM5..FH5; parts, LODs, draw groups, materials partially. |
| [`Nenkai/ForzaTools`](https://github.com/Nenkai/ForzaTools) | C# | Blob classes per type (ModelBlob, MeshBlob, VertexBufferBlob, ...). |
| [`D3FEKT/ForzaTechStudio`](https://github.com/D3FEKT/ForzaTechStudio) | C# | Car scene XML descriptors, locators, IK anchors; animation editing WIP. |
| [`PrintYourVehicle/forzatech-wrapper`](https://github.com/PrintYourVehicle/forzatech-wrapper) | Python | Automates Blender headless import of FH6 car zips. |
| [`FH1-ReImagined` carbin docs](https://github.com/FH1-ReImagined/ForzaHorizon1-ReImagined/blob/main/docs/modding/carbin-format.md) | Docs | Byte-level carbin layout (FH1, big-endian). |
| [fh2mods.com guide](https://fh2mods.com/developers/docs/guide/14-cars) | Docs | Deepest car pipeline reference (zip, carbin, modelbin, skeleton, animation, driver). |
| [QuickBMS](https://www.aluigi.altervista.org/quickbms.htm) `forza_horizon.bms` | Script | Archive-level extraction for older titles. |

### Animation

| Project | Notes |
|---|---|
| [`arves100/opengr2`](https://github.com/arves100/opengr2) | Granny parsing (older titles). |
| [`Karbust/gr2decode`](https://github.com/Karbust/gr2decode) | Granny2 format docs. |
| [`Rasetsuu/blendergranny`](https://github.com/Rasetsuu/blendergranny) | Blender Granny importer incl. Oodle decompression. |
| [`mq1n/BlenderGR2rs`](https://github.com/mq1n/BlenderGR2rs) | Rust GR2 importer/exporter. |

### Audio

| Tool | Notes |
|---|---|
| [vgmstream](https://github.com/vgmstream/vgmstream) | Decodes FSB banks to WAV. |
| `fsbext` / `fsb_aud_extr` | Split FSB banks (aluigi). |
| FMOD Bank Tools | Rebuild banks. Local copy in `D:\VisualStudio\.dumps\FH6\.ai\ext-refs\ForzaRadioModTool\Tools\FmodBankTools`. |
| ForzaRadioModTool | FMOD bank/XML workflow, ships ffmpeg + FmodBankTools. |

## 4. Conversion targets

- **Mesh / scene:** glTF 2.0 (`.glb`) is the canonical interchange — carries meshes,
  materials, textures, skins, morph targets, animations and `extras` (part names, draw
  groups, paint zones, bone names). Universally consumed by Blender, Godot, three.js,
  Babylon.js, Unreal/Unity importers.
- **Textures:** DDS (BC7/BC5/BC4/BC1) as extracted; KTX2/BasisU (or PNG) for the web viewer.
- **Audio:** WAV/FLAC for preservation; OGG/Opus for the viewer.
- **Materials:** glTF PBR approximation, preserving original `MatI` name + parameters in
  `extras`; a separate JSON keeps full fidelity.
- **Compositing:** carbin part tree drives assembly (body + upgrade parts + wheels + livery).

## 5. Interactive 3D preview

- **Web (recommended):** Vite + `three.js` (+ `GLTFLoader`, `KTX2Loader`, `DRACOLoader`,
  `AnimationMixer`) or Babylon.js. Runs locally, no install, easy part toggling/LOD
  switching/paint-zone highlighting and animation playback.
- **Desktop alternatives:** Godot 4 glTF import, Blender, or an Open3D/pyrender viewer.
- Preview features worth having: LOD switch, part show/hide from carbin tree, material
  swap, paint-zone highlight, animation clip playback, texture channel toggle.

## 6. Legal / ethical

Personal, private use on a game the user owns. Extracted assets are copyrighted by the
publisher; do not redistribute. Tools should not ship game data or decryption keys. The
project must stay offline and must not modify the game installation.

## 7. Gaps / open questions

- [ ] FH6 `.skeld` / `.clipd` (Mojo) animation format — undocumented publicly.
- [ ] FH6 `.carbin` exact layout (version 5) for this build.
- [ ] Full `.swatchbin` texture header/mip decode and channel semantics.
- [ ] Material parameter → PBR mapping.
- [ ] `zipmanifest.xml` and `ziphashseeds.xml` role in FH6.
- [x] Tested startup and effect banks contain FSB5 Vorbis. The stock driving
  loops tested use Microsoft ADPCM WAV inside method-22 EngineSynth archives.
