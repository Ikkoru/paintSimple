# Image codecs: what WIC reads here, what the own readers cost

Evidence behind PLAN.md's Read formats and Save formats rows. The code is `crates/app/src/codec.rs` and `crates/app/src/codec/`; its module documentation describes the dispatch.

## 1. WIC on this PC

`cargo test -p paintsimple list_decoders -- --ignored --nocapture` lists the installed decoders with their extensions. On Windows 11 build 26300 with the Store's JPEG XL, WebP, AV1 and Raw extensions, and neither its HEIF nor its HEVC one: Bitmap, GIF, Icon, CUR, JPEG, PNG, TIFF, DNG, JPEG XR, DirectDraw Surface, HEIF (Windows' own, whose extensions include `.avif`), WebP, Camera RAW, "HEIC Image" (a third-party decoder, below), JPEG XL. Enumerating them (COM, the factory, a registry walk) took about 10 ms; `open_types` does it once, the first time Open, Paste From or Add To Explorer needs the list.

What did not work:

- **AVIF**: without the HEIF extension, an AVIF written by ffmpeg (libaom) gets `WINCODEC_ERR_COMPONENTNOTFOUND`, and AVIFs written by ImageMagick 7.1.2 got `E_OUTOFMEMORY` from `CreateDecoderFromStream`, through WPF's decoder too. Both end in the message offering the Store's page for the missing extension.
- **DDS**: uncompressed DDS is refused ("header corrupted"); DXT1 opens.

**Third-party codecs.** WIC gives paintSimple every 64-bit decoder registered on the machine, signed or not, for the files no own reader takes first, and `open_types` lists their extensions in the Open dialog and for Open With. paintSimple takes the decoder `CreateDecoderFromStream` chooses; if that one fails, the open fails. This PC has one: "HEIC Image Decoder" (`C:\Program Files\WicHeic\wic_heic.dll`, unsigned, by prsyahmi on GitHub), whose `.heic` joins the Open dialog's HEIF line. `py -3 tools/make_heic.py <picture> <out.heic>` makes a real HEIC (ImageMagick here writes a PNG under that name, and ffmpeg has no HEIF muxer). A 320x240 one opened in paintSimple through that decoder, with neither Microsoft extension installed: right size, mean difference from the source picture under 1.3 levels per channel (the encoding is lossy). WPF's `BitmapDecoder.CodecInfo` named that decoder for the file. COM had unloaded its DLL from paintSimple by the time the open finished.

## 2. Cross-check against other decoders

The ignored test `crosscheck` reads every file in `CODEC_CROSSCHECK_DIR` and compares it with a `<file>.ref.pam` beside it. 60 test files and their references were made with ImageMagick 7.1.2 (the reference is ImageMagick's own decoding): BMP variants, ICO, CUR, TGA, PCX, DCX, Netpbm, QOI, HDR, EXR, PSD, PSB, and through WIC PNG, JPEG, GIF, TIFF, WebP, DDS, AVIF and JPEG XL. Most matched exactly or within 1 per channel. The rest are ImageMagick's own readings or writings, not ours:

| Case | ImageMagick | Ours, and why |
|---|---|---|
| EXR, PFM written by ImageMagick | stores sRGB-encoded values, unpremultiplied | linear and premultiplied, as the formats define; the `exr` crate's own writer round-trips exactly in a unit test |
| BMP ARGB1555 | alpha bit 1 reads as 128 | 255 (Pillow ignores the alpha) |
| BMP ARGB4444 | scales a 4-bit value by `v << 4` | `v * 17`, as WIC scales |
| Monochrome PCX | writes 1 as black | 1 is white, as the PCX convention and Pillow have it; a Pillow-written file matched exactly |
| Indexed PSD | writes index 160 with a 13-colour palette and short rows | not comparable |

## 3. Executable size

LTO removes a codec nothing calls, so a size means something only from a build in which every entry point is reachable (a temporary `main` that calls them). Release builds of commits `a4b48ca` and `0183263`, bytes:

| Build | Size |
|---|---|
| before the codec | 726,016 |
| codec reachable, with `jxl-oxide` and `exr` | 2,956,288 |
| without `jxl-oxide` | 1,468,416 |
| without `jxl-oxide` and `exr` | 953,344 |
| without `jxl-oxide`, `exr` and the SVG reader | 926,720 |
| `jxl-oxide` kept, its crates and `exr`'s at `opt-level = "s"` / `"z"` | 2,541,056 / 2,439,168 |

So `jxl-oxide` was about 1.49 MB, `exr` about 0.51 MB, the SVG reader (Direct2D, plus `miniz_oxide` for SVGZ, which `exr` also uses) about 27 kB, and the own readers, the WIC layer and the quantiser together about 0.20 MB. `jxl-oxide` was dropped: the Store's JPEG XL codec reads the format, and the smallest build with it (`opt-level = "z"`) was still 970,752 bytes larger than the build without it. `exr` stays: OpenEXR has no WIC codec at all. `exr` is built without its default `rayon` feature, so it starts no thread pool: an EXR decodes on the worker that opens it.

Start-up was measured with `psh startup` (GDI presenter, 15 runs after 2 warm-ups, three rounds alternating the builds): the 2,956,288-byte build against the codec-free one gave launch-to-first-frame medians of 54.5, 57.4 and 59.9 ms against 56.5, 56.1 and 59.2 ms. The extra size costs nothing measurable.

**jxl-oxide and resvg beyond size.** jxl-oxide 0.12 restored as the fallback reader (commit `b142045` with `0183263` reverted) against `b142045` itself; resvg 0.45 in a scratch binary with this workspace's release profile, against the same binary without it. Rebuild is a release build after touching `main.rs`, median of three alternated; the fat LTO re-optimises every crate each time.

| | jxl-oxide | resvg, no text | resvg with text and system fonts |
|---|---|---|---|
| Executable | +1,487,360 bytes (2,164,224 to 3,651,584) | +955,904 bytes | +2,274,304 bytes |
| Release rebuild | +13.2 s (32.7 to 45.9 s) | +7.6 s | +17.9 s |

jxl-oxide costs nothing at run time until it decodes: launch to first frame (the app's `--timing-log`, GDI presenter, 25 alternated runs) 51.6 ms against 53.0 ms without it, and 2 s after start both builds had a 14.0 MB working set and 5.9 MB of private bytes. It decodes slower than the Store's codec through WIC: a 3840x2400 photo (Windows' Spotlight wallpaper `img14.jpg`, encoded by cjxl 0.12 at effort 7) took 400.6 ms against 258.0 ms lossy (`-d 1`) and 1122.5 ms against 974.2 ms lossless (`-d 0`), medians of 7 alternated through the two readers' `decode`, built without jxl-oxide's `rayon` feature; the lossless pixels were identical, the lossy ones within 1 per channel.

resvg drew a 480x320 test picture (a gradient, two text runs, a Gaussian blur, a mask, a pattern fill, a clip path) whole in 6.3 ms, after 11-32 ms loading the system's fonts; paintSimple's Direct2D reader drew the gradient and the clip path, left out both texts, the blur and the mask, and filled the pattern black.

**resvg as the SVG reader.** The owner chose resvg with text. resvg 0.51 with `text`, `system-fonts`, `memmap-fonts` and `raster-images` (not `svgz`: the reader inflates SVGZ itself under its cap), measured in the app against the Direct2D build `4f41060`. The draw times are the reader's `decode` on the test picture above at its own size and at 3840x2560, medians of 15 after a first call that also lists the fonts, two runs each; per-package `opt-level` set for the 18 crates the root `Cargo.toml` lists:

| | Direct2D | resvg, `opt-level = 3` | resvg's crates at `"s"` | at `"z"` |
|---|---|---|---|---|
| Executable, bytes | 2,164,224 | 5,092,864 | 4,391,424 | 4,276,224 |
| Draw 480x320, ms | | 2.84, 3.37 | 2.69, 2.69 | 5.31, 5.25 |
| Draw 3840x2560, ms | | 47.65, 46.45 | 43.19, 42.47 | 185.57, 185.40 |
| First call, with the fonts listed, ms | | 18.60, 14.80 | 15.52, 16.04 | 19.98, 20.93 |

`"s"` is the build kept: 701,440 bytes smaller than `opt-level = 3` and no slower, where `"z"` saves 115,200 bytes more and draws four times slower. A release rebuild after touching `main.rs` took 46 s twice, against the Direct2D build's median of 32.7 s (the table above). Launch to first frame (the app's `--timing-log`, GDI presenter, 25 alternated runs on the 200% monitor): 49.3 ms against 48.5 ms. 2 s after opening the test picture (medians of 3, the 100% monitor), the working set was 16.9 MB against Direct2D's 21.6 MB and private bytes 8.4 MB against 9.6 MB: Direct2D and WIC's DLLs no longer load for an SVG, and the font list costs less than they did. Without a file both builds held 14.9 MB and 8.4 MB.

## 4. Imports

The codec's COM calls (`CoInitializeEx`, `CoCreateInstance`, `CreateStreamOnHGlobal`, and `PropVariantClear` in `PROPVARIANT`'s `Drop`) import `ole32.dll`, which `crates/app/build.rs` delay-loads, so it loads at the first file operation rather than at start-up. Naming another DLL does not move them: `windows::core::link!("combase.dll" ...)` and `#[link(name = "combase", kind = "raw-dylib")]` both still resolved through the `windows` crate's import library, which files these functions under ole32. `dumpbin /imports` on a release build lists `ole32.dll` among the delay-load imports only.

## 5. A miscompile

`util::scale_to_8` widens an n-bit channel by bit replication. Written as a `while` loop stepping by `bits`, inlined into the BMP reader's pixel loop at opt-level 1 (the dev profile here), rustc 1.100.0 produced code that raised `STATUS_INTEGER_DIVIDE_BY_ZERO` in safe code; `#[inline(never)]` made it disappear, and a standalone copy did not reproduce it. The function uses a doubling loop instead, and `bitmaps_wic_writes_read_as_wic_reads_them` pins it.
