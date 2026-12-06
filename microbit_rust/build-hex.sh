#!/bin/sh
# Build and convert to a .hex you can drag onto the MICROBIT drive.
set -e
cd "$(dirname "$0")"
cargo build --release
OBJCOPY="$(find "$(rustc --print sysroot)" -name llvm-objcopy -type f | head -1)"
"$OBJCOPY" -O ihex target/thumbv7em-none-eabihf/release/microbit_rust microbit_rust.hex
echo "Built $(pwd)/microbit_rust.hex"
