# Snaptern offline ML

Call the image operations on a worker thread. Availability checks only inspect files. The first inference loads the CPU runtime and the requested sessions. One mutex serializes inference and eviction. Sessions and dictionaries are dropped after three minutes of inactivity or on `release_models()`. The process retains the small ORT environment to allow sessions to reopen.

## Runtime for packaging

Use Microsoft ONNX Runtime **1.23.2**, C API **23**, with Rust `ort = "=2.0.0-rc.15"`, `default-features = false`, `load-dynamic` and `api-23`. The Rust binding requires Rust 1.92 or later, and `earshot` (voice detection) requires 1.95. Microsoft discontinued macOS x86_64 binaries in 1.24. The following CPU archive names and SHA-256 digests come from Microsoft's published GitHub ReleaseEvent. [Archived release event, 2025-10-25 04 UTC](https://data.gharchive.org/2025-10-25-4.json.gz) · [Upstream release](https://github.com/microsoft/onnxruntime/releases/tag/v1.23.2)

| Target | Release archive | SHA-256 |
|---|---|---|
| Linux x64 | `onnxruntime-linux-x64-1.23.2.tgz` | `1fa4dcaef22f6f7d5cd81b28c2800414350c10116f5fdd46a2160082551c5f9b` |
| Linux ARM64 | `onnxruntime-linux-aarch64-1.23.2.tgz` | `7c63c73560ed76b1fac6cff8204ffe34fe180e70d6582b5332ec094810241e5c` |
| Windows x64 | `onnxruntime-win-x64-1.23.2.zip` | `0b38df9af21834e41e73d602d90db5cb06dbd1ca618948b8f1d66d607ac9f3cd` |
| Windows ARM64 | `onnxruntime-win-arm64-1.23.2.zip` | `1cfe88b6435df3b5fb0e9f6bd7d6f5df1e887b6174de7f6e2a47bab956f3f168` |
| macOS ARM64 | `onnxruntime-osx-arm64-1.23.2.tgz` | `b4d513ab2b26f088c66891dbbc1408166708773d7cc4163de7bdca0e9bbb7856` |
| macOS x64 | `onnxruntime-osx-x86_64-1.23.2.tgz` | `d10359e16347b57d9959f7e80a225a5b4a66ed7d7e007274a15cae86836485a6` |

The upstream GitHub downloads returned HTTP 404 on 2026-11-27. Microsoft's CPU NuGet package contains all six native builds and their notices. SHA-256 is `25fe172f7fcdf34f2b5b02c8b997f6b88abc282956849d4af4335af23d0c4e4a`. Extract `runtimes/{linux-x64,linux-arm64,win-x64,win-arm64,osx-x64,osx-arm64}/native/` for the target, plus LICENSE and ThirdPartyNotices.txt. [Microsoft package](https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime/1.23.2/microsoft.ml.onnxruntime.1.23.2.nupkg) · [NuGet package hash](https://api.nuget.org/v3/catalog0/data/2025.10.25.04.09.18/microsoft.ml.onnxruntime.1.23.2.json)

The loader checks `ORT_DYLIB_PATH`, the executable directory, its sibling `../lib`, macOS `../Frameworks` and `../Resources`, then `<data_dir>/onnxruntime`. Debug builds also search the repository's `third_party/onnxruntime/lib`. Use the unversioned library name `libonnxruntime.so`, `libonnxruntime.dylib`, or `onnxruntime.dll`, or set the override to the exact file. The override requires no mutation of the process environment after startup.

## Model bundles

Run `scripts/fetch-models.sh lite` or `scripts/fetch-models.sh full /path/to/models`. The destination uses a flat layout. Each download is pinned and SHA-256 checked before installation. The full bundle includes the entire lite bundle. Sizes below are download bytes.

| Bundle | Local files | Model bytes | Dictionary bytes | License and pinned source |
|---|---|---:|---:|---|
| Lite | `det.onnx` | 4,826,518 | | Apache-2.0, [PaddleOCR v5 mobile detector](https://huggingface.co/PaddlePaddle/PP-OCRv5_mobile_det_onnx/resolve/e6f4fa85f00e168c862bc462aebca69eef9b3d3d/inference.onnx) |
| Lite | `english.onnx`, `english.txt` | 7,830,888 | 1,416 | Apache-2.0, [English model](https://huggingface.co/monkt/paddleocr-onnx/resolve/7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65/languages/english/rec.onnx) · [dict](https://huggingface.co/monkt/paddleocr-onnx/resolve/7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65/languages/english/dict.txt) |
| Lite | `latin.onnx`, `latin.txt` | 7,862,832 | 1,634 | Apache-2.0, [Latin model](https://huggingface.co/monkt/paddleocr-onnx/resolve/7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65/languages/latin/rec.onnx) · [dict](https://huggingface.co/monkt/paddleocr-onnx/resolve/7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65/languages/latin/dict.txt) |
| Lite | `u2netp.onnx` | 4,574,861 | | Apache-2.0 [U²-Net](https://github.com/xuebinqin/U-2-Net/blob/master/LICENSE), [ONNX distribution by rembg](https://github.com/danielgatis/rembg/releases/download/v0.0.0/u2netp.onnx) |
| Lite | `rvm.onnx` | 14,975,696 | | GPL-3.0, [Robust Video Matting MobileNetV3 FP32](https://github.com/PeterL1n/RobustVideoMatting/releases/download/v1.0.0/rvm_mobilenetv3_fp32.onnx) |
| Full | `chinese.onnx`, `chinese.txt` | 84,468,836 | 74,012 | Apache-2.0, [Chinese/Japanese model](https://huggingface.co/monkt/paddleocr-onnx/resolve/7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65/languages/chinese/rec.onnx) · [dict](https://huggingface.co/monkt/paddleocr-onnx/resolve/7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65/languages/chinese/dict.txt) |
| Full | `korean.onnx`, `korean.txt` | 13,401,252 | 47,451 | Apache-2.0, [Korean model](https://huggingface.co/monkt/paddleocr-onnx/resolve/7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65/languages/korean/rec.onnx) · [dict](https://huggingface.co/monkt/paddleocr-onnx/resolve/7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65/languages/korean/dict.txt) |
| Full | `birefnet-lite.onnx` | 114,538,221 | | MIT, [BiRefNet-lite FP16](https://huggingface.co/onnx-community/BiRefNet_lite-ONNX/resolve/de15b22ba131738a16dff04aab8bdf8dc32e3ac1/onnx/model_fp16.onnx) |

Model lookup checks `SNAPTERN_MODELS`, `models/` next to the executable, macOS `../Resources/models`, then `<data_dir>/models`. Debug builds also search the repository's `models/`. Each recognizer and its dictionary must share a directory. Set `SNAPTERN_DATA_DIR` to override the application's data directory.

`recognize_text` defaults to Latin. Pass the app's `Settings::ocr_languages` as `OcrOptions { languages }` to `recognize_text_with`. English alone selects the English model. English plus Latin selects Latin. Installed, enabled CJK and Korean recognizers run on the same detected crops, retaining the highest-confidence reading per crop. The Latin dictionary contains all 19 requested characters **á č ď é ě í ľ ĺ ň ó ô ŕ ř š ť ú ů ý ž**.

`remove_background` selects BiRefNet-lite when installed and U²-Netp otherwise. For fast previews, use `remove_background_with(image, BackgroundPreference::Fast)`. Both return original-size RGBA pixels with the mask multiplied into the existing alpha channel.

## Webcam person matte

`PersonStage::look` finds the person in each webcam frame for the camera bubble of screen recordings: a matte for a blurred or removed background, and the auto-centred view (`snaptern_core::framing`).
It runs Robust Video Matting (`rvm.onnx`) on the frame scaled to 512 pixels on the long side with `downsample_ratio` 0.375.
RVM carries recurrent state between frames, so the matte stays stable at hair and edges; a backwards or large time jump (a seek) resets it.
RVM was chosen over MediaPipe Selfie, PP-HumanSeg, SINet, MODNet, U²-Netp and BiRefNet-lite: it is the only one with temporal memory, so it does not flicker, and it stays within a frame budget on a laptop CPU.
U²-Netp (about 180 ms per frame) and BiRefNet-lite (seconds) are for still images only.
A missing model or a failed frame shows the plain bubble.

## Speech

`transcribe_speech` reads 16 kHz mono samples once and finds speech with `earshot` voice detection over 16 ms frames.
Each stretch of speech is padded by 0.2 s on both sides and transcribed once it has ended; stretches less than 1.5 s apart share one chunk.
Speech that goes on for 25 s is cut at its quietest moment after the first 15 s, so memory stays at one chunk plus the detector's state.
`detect_speech` runs the voice detection alone and needs no model.
When the progress callback returns `false`, both stop and return what they found so far.

`speech_engine()` picks Parakeet TDT 0.6B v3 when it is installed, otherwise Whisper tiny.en (English only, the `whisper/` folder that `transcribe` uses).
Parakeet recognizes 25 European languages with punctuation and capitals, and times every word.
Whisper times sentences, so its words share each sentence's time in proportion to their length.

Run `scripts/fetch-models.sh speech [dest]` to install Parakeet into `parakeet-tdt-0.6b-v3/` inside the models folder.
The app installs it into `parakeet_install_dir()`, which is `<data_dir>/models/parakeet-tdt-0.6b-v3`.
A folder counts only when all three files have their full size.

| Local file in `parakeet-tdt-0.6b-v3/` | Bytes | SHA-256 |
|---|---:|---|
| `encoder-model.int8.onnx` | 652,183,999 | `6139d2fa7e1b086097b277c7149725edbab89cc7c7ae64b23c741be4055aff09` |
| `decoder_joint-model.int8.onnx` | 18,202,004 | `eea7483ee3d1a30375daedc8ed83e3960c91b098812127a0d99d1c8977667a70` |
| `vocab.txt` | 93,939 | `d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d` |

The files come from the [int8 ONNX export by istupakov](https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/tree/8f23f0c03c8761650bdb5b40aaf3e40d2c15f1ce) of [NVIDIA's model](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3), licensed under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).
Show `PARAKEET_CREDIT` wherever the model is offered or used.

The NeMo log-mel features are computed in Rust, so the export's `nemo128.onnx` and `config.json` are not needed.
They use the filter bank and float32 rounding of [onnx-asr](https://github.com/istupakov/onnx-asr) (MIT): the int8 encoder is sensitive enough to rounding that other choices move commas.
On the same ONNX Runtime, the JFK sample gives exactly onnx-asr's words and frames.
ONNX Runtime releases round int8 kernels differently: with 1.23, one comma and one word's timing change.

Tests that need models and a 16 kHz mono WAV are ignored by default:

```bash
SNAPTERN_MODELS=<models dir> SNAPTERN_SPEECH_WAV=<jfk.wav> cargo test -p snaptern-ml --test speech -- --ignored
SNAPTERN_MODELS=<models dir> SNAPTERN_SPEECH_WAV=<jfk.wav> ORT_DYLIB_PATH=<libonnxruntime 1.32> \
    cargo test -p snaptern-ml --lib matches_the_reference_decoder -- --ignored
```
