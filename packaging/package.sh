#!/usr/bin/env bash
# Builds what people can install without Rust, into dist/:
#   kilit-VERSION-SYSTEM-ARCHITECTURE.tar.gz and its .sha256
# It publishes nothing. On macOS, SIGN_ID chooses the signature as for `make build`.
set -euo pipefail
cd "$(dirname "$0")/.."

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
grep -q "<string>$version</string>" packaging/macos/Info.plist || { echo "Info.plist has another version than $version" >&2; exit 1; }
case "$(uname -s)" in
  Darwin) system=macos ;;
  Linux) system=linux ;;
  *) system=windows ;;
esac
# What the compiler builds for, not what the computer could run.
architecture=$(rustc -vV | sed -n 's/^host: \([^-]*\).*/\1/p')
name=kilit-$version-$system-$architecture

# Otherwise the programs contain the paths of this computer, and so its user's name.
home=${HOME%/}
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$home=/build --remap-path-prefix=$PWD=/kilit"
export CFLAGS="${CFLAGS:-} -ffile-prefix-map=$home=/build"
if [ "$system" = windows ]; then
  unset CFLAGS
  # So that people do not need Microsoft's Visual C++ runtime.
  RUSTFLAGS="$RUSTFLAGS -C target-feature=+crt-static"
fi

rm -rf "dist/$name"
mkdir -p "dist/$name"
if [ "$system" = macos ]; then
  make build
  cp -R target/*.app "dist/$name/"
  programs=("dist/$name"/*.app)
else
  cargo build --release --workspace --locked
  exe=; [ "$system" != windows ] || exe=.exe
  for program in kilit secretd kilit-app; do cp "target/release/$program$exe" "dist/$name/"; done
  programs=("dist/$name")
fi
if [ "$system" != windows ] && grep -rqaE "(^|[^[:alnum:]_])$home/" "${programs[@]}"; then
  echo "the programs contain $home" >&2
  exit 1
fi
if [ "$system" = windows ] && grep -qai "vcruntime140.*\.dll" "${programs[@]}"/*.exe; then
  echo "the programs need the Visual C++ runtime" >&2
  exit 1
fi
cp LICENSE "dist/$name/"
cp "packaging/$system/INSTALL.md" "dist/$name/"

cd dist
tar -czf "$name.tar.gz" "$name"
rm -rf "$name"
if command -v sha256sum >/dev/null; then sha256sum "$name.tar.gz"; else shasum -a 256 "$name.tar.gz"; fi | tee "$name.tar.gz.sha256"
