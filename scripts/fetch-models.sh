#!/usr/bin/env bash
# Fetch the offline bundle during packaging or development. Runtime never downloads models,
# except the optional speech model when the user asks for it (crates/ml PARAKEET_FILES).
# lite and full: OCR and background removal. speech: Parakeet TDT 0.6B v3 (about 670 MB).
set -euo pipefail
bundle=${1:-lite}
case "$bundle" in lite|full|speech) ;; *) echo "usage: $0 [lite|full|speech] [dest]" >&2; exit 2 ;; esac
[[ $# -le 2 ]] || exit 2
dest=${2:-"$(cd "$(dirname "$0")/.." && pwd)/models"}
mkdir -p "$dest"
temp=$(mktemp -d "$dest/.fetch.XXXXXXXX")
trap 'rm -rf "$temp"' EXIT

digest() {
    if command -v sha256sum >/dev/null; then sha256sum < "$1"
    else shasum -a 256 < "$1"; fi | awk '{print $1}'
}
fetch() {
    local name=$1 sha=$2 url=$3
    if [[ -f "$dest/$name" && $(digest "$dest/$name") == "$sha" ]]; then return; fi
    # Eight retries wait four minutes in total.
    if ! curl --fail --location --silent --show-error --retry 8 --output "$temp/$name" "$url"; then
        echo "Could not download $url" >&2
        exit 1
    fi
    if [[ $(digest "$temp/$name") != "$sha" ]]; then echo "SHA-256 mismatch for $name" >&2; exit 1; fi
    mv -f "$temp/$name" "$dest/$name"
}

if [[ $bundle == speech ]]; then
    hf=https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/8f23f0c03c8761650bdb5b40aaf3e40d2c15f1ce
    dir=parakeet-tdt-0.6b-v3
    mkdir -p "$temp/$dir" "$dest/$dir" "$temp/licenses" "$dest/licenses"
    fetch $dir/encoder-model.int8.onnx 6139d2fa7e1b086097b277c7149725edbab89cc7c7ae64b23c741be4055aff09 \
        $hf/encoder-model.int8.onnx
    fetch $dir/decoder_joint-model.int8.onnx eea7483ee3d1a30375daedc8ed83e3960c91b098812127a0d99d1c8977667a70 \
        $hf/decoder_joint-model.int8.onnx
    fetch $dir/vocab.txt d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d $hf/vocab.txt
    fetch licenses/Parakeet.txt d557539df68e771cc1eedcc91d13f70fca930e508d11eedcafa4b15db49e3744 \
        https://raw.githubusercontent.com/spdx/license-list-data/v3.25.0/text/CC-BY-4.0.txt
    exit 0
fi

rec=https://huggingface.co/monkt/paddleocr-onnx/resolve/7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65/languages
recognizer() {
    fetch "$1.onnx" "$2" "$rec/$1/rec.onnx"
    fetch "$1.txt" "$3" "$rec/$1/dict.txt"
}
fetch det.onnx a431985659dc921974177a95adcfbb90fd9e51989a5e04d70d0b75f597b6e61d \
    https://huggingface.co/PaddlePaddle/PP-OCRv5_mobile_det_onnx/resolve/e6f4fa85f00e168c862bc462aebca69eef9b3d3d/inference.onnx
recognizer english 4e16deb22c4da6468bdca539b2cd3c8687825538b67109177c47d359ab994cd7 e025a66d31f327ba0c232e03f407ae8d105e1e709e7ccb3f408aa778c24e70d6
recognizer latin 614ffc2d6d3902d360fad7f1b0dd455ee45e877069d14c4e51a99dc4ef144409 3c0a8a79b612653c25f765271714f71281e4e955962c153e272b7b8c1d2b13ff
fetch u2netp.onnx 309c8469258dda742793dce0ebea8e6dd393174f89934733ecc8b14c76f4ddd8 \
    https://github.com/danielgatis/rembg/releases/download/v0.0.0/u2netp.onnx
fetch rvm.onnx 88d4531297118f595bf2fd60f6f566aec2e559393802d1f436c380f0cbbd2828 \
    https://github.com/PeterL1n/RobustVideoMatting/releases/download/v1.0.0/rvm_mobilenetv3_fp32.onnx
if [[ $bundle == full ]]; then
    recognizer chinese 26fa4f47060f58e25962b9af6beaee05c8182b90e026c4ecc6db165d9dfdc38a d1979e9f794c464c0d2e0b70a7fe14dd978e9dc644c0e71f14158cdf8342af1b
    recognizer korean 322f140154c820fcb83c3d24cfe42c9ec70dd1a1834163306a7338136e4f1eaa a88071c68c01707489baa79ebe0405b7beb5cca229f4fc94cc3ef992328802d7
    fetch birefnet-lite.onnx d39b897ceb16ae654c1731f3dba0cf9b368d9cae74b5a57459b455cc8bfec402 \
        https://huggingface.co/onnx-community/BiRefNet_lite-ONNX/resolve/de15b22ba131738a16dff04aab8bdf8dc32e3ac1/onnx/model_fp16.onnx
fi

mkdir -p "$temp/licenses" "$dest/licenses"
fetch licenses/PaddleOCR.txt 3840c5c0c61c294264d2dd77b8777be6ddd90121ef4e0e64abcd22edea581d6e \
    https://raw.githubusercontent.com/PaddlePaddle/PaddleOCR/b9da97bea9db53ea5cbb1c32bf5c53b9d09be7b1/LICENSE
fetch licenses/U-2-Net.txt c71d239df91726fc519c6eb72d318ec65820627232b2f796219e87dcf35d0ab4 \
    https://raw.githubusercontent.com/xuebinqin/U-2-Net/89d9a2e60d4e114de742feb17ea62445f1c9f4e5/LICENSE
fetch licenses/rembg.txt 90a3215072968fd304669c5389f04f1274a587abdd0507d99dead0f5511f8999 \
    https://raw.githubusercontent.com/danielgatis/rembg/7fb6683169d588f653281d53c3c258838194c950/LICENSE.txt
fetch licenses/RobustVideoMatting.txt 8b1ba204bb69a0ade2bfcf65ef294a920f6bb361b317dba43c7ef29d96332b9b \
    https://raw.githubusercontent.com/PeterL1n/RobustVideoMatting/53d74c6826735f01f4406b5ca9075eee27bec094/LICENSE
if [[ $bundle == full ]]; then
    fetch licenses/BiRefNet.txt 92a7089e0915fc32bc40067560b398f1e6a7a5958abd7d04eda393629a5acefb \
        https://raw.githubusercontent.com/ZhengPeng7/BiRefNet/2713d1293ce8a923d5878f1f30177b78770bf24c/LICENSE
fi
