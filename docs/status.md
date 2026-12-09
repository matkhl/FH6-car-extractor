# Implementation status

Last updated: 2026-12-09

## Toolchain

- Rust 1.100.1 (MSVC), Bevy 0.20.1, bevy_egui 0.43.1, rfd 0.18.
- Verified on this machine: RTX 5090, Vulkan backend, the app launches and renders.

## Phase progress

| Phase | Status | What is done |
|---|---|---|
| 0 – Foundation | **Done** | `fh6-core`: install locate/validate, JSON config (game dir, workspace, selected cars, preview car), car enumeration (705 cars), zip extraction with CRC + zip-slip checks, extract manifest. Unit tests pass. |
| 1 – Asset parsing | **Partial** | Reads model geometry, rigid bone transforms, wheel morphs, UV sets, material instance overrides and BC-compressed swatches. The v7 carbin reader resolved stock model instances in all 705 installed car archives. |
| 2 – Conversion | **Partial** | Exports stock body parts, wheels and the material draws for the requested LOD. Supported surfaces retain clearcoat, tinted paint reflections, normal maps, packed occlusion/roughness/metallic maps and cutout masks. Lamp materials carry emission maps and trigger weights. |
| 3 – Preview app | **Done** | One car library with readable names, preview on click, arrow keys and an export checkbox. Inspector tabs, a settings dialog and a controls hint. Background loading with a per-build GLB cache. A damped orbit camera framed to the car, with chase mode, preset shots and a turntable. A vehicle model with real gearing and Ackermann steering, body pitch and roll. Day, dusk, night and studio scenes with bloom, SSAO and SMAA. Headlights project onto the road. |
| 4 – Animations | **Partial** | Mojo `.skeld`/`.clipd` container characterized (magic, header fields, padding, inline strings) and documented in `docs/animations.md`; audio event names extracted. Full clip graph **not** decoded. Interim: key-triggered part animation (`1`–`4` doors/hood/trunk) swinging real skeleton bones about their real pivots. |
| 5 – Audio | **Stock engine synth working** | Exports stock FMOD and EngineSynth recordings to PCM WAV with source attribution and authored throttle tables. Each car's `engine.json` describes layers, curves, cycle-counted loops and one-shot pools. The preview plays it through a phase-locked synth with power-preserving crossfades, event one-shots, a limiter and reverb. An offline render checks each car's mix. |
| 6 – Scale / polish | **Partial** | The preview and CLI export a selection into a portable folder (format version 2). It holds editable glTF levels, PNGs, assembly metadata, deduplicated shared sources, audio indexes and engine profiles. It also has structured warnings, an exporter stamp, an audio-reader preflight and JSON schemas. A GLB per car and the original archives are optional. |

## Verified end-to-end

1. `cargo run -p fh6-core --example extract_one -- SUB_WRXSTi_04` → 274 entries, 81.8 MB, CRC-checked.
2. Mustang, WRX and NSX body draws matched stock model membership and LOD masks at road LODs 0, 1 and 2. A material split on the same mesh can yield several draw nodes.
3. The Mustang LOD1 GLB contains 52,891 triangles. Its shared semi-slick tires measure 0.3371 m and 0.3439 m in radius against nominal front/rear values of 0.33755 m and 0.34455 m. The exporter deforms the rim barrel, bead and tread separately and retains each side's tire model.
4. Mustang and Porsche GT3 RS previews rendered in Bevy on Vulkan. Normal driving input rolled the tires, rims and rotors together and steered the front calipers. Additional GLB checks covered the three-wheel Peel and Reliant, six-wheel VelociRaptor, and hub-attached Fairlady Z rims.
5. Compared the 1968 Mustang GT 390 Forza Edition and 2023 Porsche 911 GT3 RS in the native preview at road LOD0, and loaded both through the app at LOD1. Fixed views covered paint, headlight and running-light activation, braking and release in daylight and at dusk. Braking while moving also activated the stop lamps. The Mustang uses a shared tail/stop emitter at one eighth intensity for running lights. The Porsche also has dedicated stop lamps and an opaque inner projector behind its clear cover.
6. Stock projector placement and preset lookup succeeded in all 705 installed car archives. Of these, 697 cars reference two stock forward projectors, two cars reference one, one car references three, and five cars reference four. The Mustang references halogen and the Porsche references xenon. Their presets supply the beam color, range and separate left and right projection textures.
7. Matched the Mustang's British Racing Green body and Alfa White stripes, and the Porsche's Smoke body, Rosso Bologna rims and Guards Red graphics, to their factory paint zones. Converted the game's left-handed geometry, normals, winding and attachment pivots to right-handed glTF space. In the native preview the Porsche's side lettering reads correctly, the left projector and steering wheel are on the driver's side, and the left door opens outward.
8. A fixed-camera comparison isolated rectangular shadows on the Porsche's painted front bumper to its ambient-occlusion atlas. Sampling it with the shader's authored `TEXCOORD2` removed the rectangles and retained shading in the intake and panel seams.
9. The NSX Type S and 911 GT3 RS export has 14 glTF models and 685 linked PNGs. Both cars have distinct starters. Their revised stock-audio pack contains 183 driving WAVs and 151 unique effect WAVs, including shared effects. All 334 WAVs were matched to bank indexes and car XML assignments. The two intake sources contain 26 digitally silent recordings. An independent FFmpeg decode of Porsche idle, acceleration and deceleration matched the exported PCM samples exactly.
10. Exported the saved traffic-bus selection through the native preview's folder picker. It produced six road LODs and reported its missing audio assignments. A catalog-wide audio lookup found main engine archives for 689 of 705 cars and assigned startup banks for 665. Some cars share recordings.
11. Verified the NSX hood and glazed rear hatch rising in the native preview. Checked exported hinge transforms on the NSX, Porsche and Mustang FE for upward travel and return to the closed geometry. The GT3 RS has a movable hood and a fixed rear lid.
12. Rendered the Porsche preview's startup, idle, acceleration and coast through its playback systems into an in-memory audio device. The measured idle settled at 776 RPM, with separate on-load and off-load bands as the throttle changed.

13. Rendered the GT3 RS and NSX Type S test drives and RPM sweeps offline through the preview synth. Neither has clicks in the engine loops or road noise, and neither clips. Before waveform alignment, several neighbouring loops were anti-correlated: Exhaust 3612↔4218 RPM on the GT3 RS measured −0.94. Their crossfades dipped by up to 5.3 dB. After alignment, every engine and exhaust pair correlates positively. The GT3 RS sweep stays within 2.7 dB of its trend and passes. The NSX stays within 2.6 dB on load. Off load it dips 3.8 dB at about 1660 RPM, against a 3.0 dB limit. Its 1707 RPM decel recording dips 2.9 dB on its own.
14. The vehicle model on GT3 RS gearing reaches 100 km/h in about 3.3 s and 200 km/h in about 10 s.
15. Exported the GT3 RS and NSX Type S as a version 2 pack with `--glb`. Both cars have `audio_complete`, every loop file named by `engine.json` exists, and the reader preflight reads `installed`.
16. The game stores a tangent set per UV set (`TANGENT0`–`TANGENT2`, 10:10:10:2). On the GT3 RS and NSX Type S, 97–99.9% of them run along +u of their UV set, and the top bit of the 2-bit field gives the handedness. The exporter writes them for every normal-mapped draw, through bone, wheel-fit and material UV transforms. In the GT3 RS LOD0 GLB, 99.8% follow +u of the normal map's UVs and 99.9% match the handedness Bevy's MikkTSpace gives. Meshes without a stored set get tangents from their UV gradients.

The Mustang archive inventory contains 185 entries, including the Work Emotion rim model. The rubber tire model comes from the shared `tire_semi_slick_FE.zip` archive. The car ZIP inventory is recorded in REA evidence `ev_8487481fdba79631108bbde4895aec83898c37d8b63c7d7ac372a9a20f4ae01b`.

## Known limitations

- The local fitment catalog covers 638 of 705 installed cars. A missing size uses a 0.34 m preview radius. A missing tire or rim asset uses generated geometry. Asset warnings appear in the preview and CLI. Import instructions are in the [README](../README.md).
- Paint uses the first manufacturer preset and its named paint zones on the stock car. The converter represents flake color and coverage as an averaged reflection under the clearcoat. Individual flakes, selectable palettes, custom liveries and the full set of paint shaders remain open.
- Exterior lamp materials support headlight, running/DRL and brake states. Reverse lights, indicators, hazard timing and fog lights remain open. The daylight and dusk inspection scenes use representative game emissive settings. The road lights use the authored patterns with an estimated peak intensity. View-dependent lens distortion, indirect glow on surrounding bodywork and per-car exposure calibration remain open. Standalone GLBs start with the lamps off and include material channel metadata for other viewers.
- Dynamic tire wear remains open.
- Cars can share starter and effect banks. Trace a WAV through its bank index to the car manifest for the XML assignment and available stock-equipment or animation evidence. The preview plays the cycle-locked loops with an automatic gearbox. The authored granular sweeps are not decoded. Binding the sounds in a target game remains integration work.
- The vehicle model is calibrated for feel, not per-car performance: every car pulls like a sports car in its lower gears. Torque curves and masses are not read from the game.
- Warning codes are assigned from the message text. New message wording can fall back to `general`.
- Door/hood/trunk motion is procedural about real bone pivots; the game's authored
  `Mojo` clips are not decoded (see `docs/animations.md`).
- The parsing layer uses `forzatech-formats` (GPL-3.0-or-later). This tool is private and
  not distributed; if it ever is, the GPL obligations apply. The alternative is a full
  clean-room reimplementation of the mesh decoders.

## Next milestones

1. Extend paint shader coverage and decode the remaining exterior signal and reverse-light states.
2. Reverse the `Mojo` serializer in `forzahorizon6.exe`; export real clips.
3. Decode the authored granular sweeps.
4. Exercise full model conversion across the catalog and extend shared shader coverage for traffic vehicles.
