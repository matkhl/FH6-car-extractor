# FH6 Animation Assets ("Mojo") — analysis notes

Status: partially characterized. Full clip decoding is **not** done.

## Files

A car ships `Scene/animations/Mojo/`:

| File | Size (WRX STi) | Role |
|---|---|---|
| `MojoConfig.xml` | small | Gauge normalisers, Autovista events (`doorLF`, `doorRF`, `hood`, `trunk`) |
| `skeleton.skeld` | 8 KiB | Skeleton for the Mojo graph |
| `clip/carclips_<n>.clipd` | 32 KiB | Clip tracks + audio events |
| `../<car>.avpins` | ~96 KiB | Animation state machine (XML): states (`LeftFrontDoorClosed`, …), views, locators |

Older Forza titles used RAD Granny `.gr2` + `.gsf`. FH6 replaces these with the
Mojo container.

## Established facts (checked against real files)

- Magic: `cc 14 a4 b1` (u32 LE `0xb1a414cc`) at offset 0, in both `.skeld` and `.clipd`.
- Files are padded with zeros to a 4 KiB boundary (`8192`, `32768`).
- **Not wholly encrypted or compressed**: `clipd` contains readable, inline
  ASCII strings. The evidence is `AudioEvent:/Master/Cars/Autovista/AV_DOOROPEN_L`
  at file offset `0x1118`, preceded by a `u32` length (`0x2f` = 47).
- No zstd / lz4 / zlib / gzip / bzip2 / xz magic is present.
- Byte 0x40..0x7f is identical between `skeleton.skeld` and `carclips.clipd`,
  so it is a shared structural block, not per-file payload.

## Header (first 0x40 bytes)

Common shape, as raw u32 LE:

| Offset | `skeleton.skeld` | `carclips_364.clipd` | Note |
|---|---|---|---|
| 0x00 | `b1a414cc` | `b1a414cc` | magic |
| 0x04 | `0007be01` | `000c0401` | per-kind |
| 0x08 | `0007b200` | `000bf800` | per-kind |
| 0x0c | `9882e000` | `9882e000` | shared |
| 0x10 | `5accb8ac` | `5accb8ac` | shared |
| 0x14 | `0007aee3` | `000bf4e3` | per-kind |
| 0x18 | `00000a00` | `00001000` | count-like |
| 0x1c | `00000800` | `00000800` | shared |
| 0x20 | `7698ce00` + `82b341e2` | same | shared id |
| 0x28 | `51b7e205 fdc126d2` | `c1245305 81fe38ed` | per-file hash |
| 0x30 | `0000b5f2` | `0000b5b5` | |
| 0x34 | `7f5efe00 0bd03c52` | same | shared |
| 0x3c | `00000131` | `00000131` | 305 |

The meaning of the per-kind fields is **not** established; they are recorded,
not interpreted.

## Readable content

`carclips_364.clipd` contains exactly eight audio-event strings:

```
AudioEvent:/Master/Cars/Autovista/AV_DOORCLOSE_L
AudioEvent:/Master/Cars/Autovista/AV_DOORCLOSE_R
AudioEvent:/Master/Cars/Autovista/AV_DOOROPEN_L
AudioEvent:/Master/Cars/Autovista/AV_DOOROPEN_R
AudioEvent:/Master/Cars/Autovista/AV_HOODCLOSE
AudioEvent:/Master/Cars/Autovista/AV_HOODOPEN
AudioEvent:/Master/Cars/Autovista/AV_TRUNKCLOSE
AudioEvent:/Master/Cars/Autovista/AV_TRUNKOPEN
```

`skeleton.skeld` holds no readable strings (bone names are presumably hashed).

`fh6-core::animation` exposes `parse_header`, `printable_strings` and `scan`
(with unit tests), so metadata can be harvested without guessing at the graph.

## Why this is not fully decoded yet

The payload is an object-graph serialization (counts, type tags, inline strings,
mixed integer/float records). Decoding it correctly requires the game's
serializer/deserializer (`Mojo` reader in `forzahorizon6.exe`) rather than
pattern matching. That is a dedicated reverse-engineering task using the IDA/RE
toolchain described in the sibling `.dumps/FH6` knowledge base.

## Interim part animation (implemented instead)

Because the clip payload is undecoded, the preview app animates **real skeleton
bones** procedurally:

- The GLB exporter writes each mesh's bone name and the bone's global pivot
  into node `extras` (`bone`, `bonePivot`).
- The app tags those nodes (`CarPart`) on load.
- Keys `1`/`2`/`3`/`4` swing left door, right door, hood and trunk by rotating
  each part about its real bone pivot (Y axis for doors, X for hood/trunk),
  eased over time.

This is not the game's authored clip, but it moves the correct parts about the
correct pivots. It will be replaced by decoded Mojo clips once the format is
reversed.

## Next steps

1. Locate the Mojo reader in `forzahorizon6.exe` (IDA MCP) and recover the object schema.
2. Map `.clipd` track records to bone hashes and transform curves.
3. Export clips as glTF animations and bind them to the same keys.
