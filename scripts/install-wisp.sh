#!/bin/sh
set -eu

# Optional, per-user installation. No Python environment in the source tree.
root="$HOME/.local/share/ex/wisp"
revision=673aec7b4bb7468c5f3aaa5a40cb399f28ef1650
url="https://huggingface.co/philipjohnbasile/wisp-coder-110m/resolve/$revision"
sha=5432d5cdc52b1b07e5c1f6e253ae03d03a2788ab9ba6f70081225948b83b79a0

command -v uv >/dev/null || { echo 'Install uv first: brew install uv' >&2; exit 1; }
mkdir -p "$root"
cd "$root"
if [ ! -x venv/bin/python ]; then
    uv venv --python 3.12 venv
fi
uv pip install --python venv/bin/python 'mlx-lm==0.32.2'
if [ ! -d model ]; then
    tmp=$(mktemp -d ./model.XXXXXXXX)
    trap 'rm -rf "$tmp"' EXIT
    for file in config.json tokenizer.json tokenizer_config.json model.safetensors; do
        curl -fLsS --retry 2 "$url/$file" -o "$tmp/$file"
    done
    echo "$sha  $tmp/model.safetensors" | shasum -a 256 -c -
    mv "$tmp" model
fi
printf 'Wisp installed in %s. Restart ex. F1: Toggle AI Completion.\n' "$root"
