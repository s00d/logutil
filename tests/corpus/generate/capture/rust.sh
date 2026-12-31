run rust alpine sh -c 'apk add -q --no-cache cargo && mkdir -p /src/src && cd /src && cp /gen/apps/rust/Cargo.toml . && cp /gen/apps/rust/main.rs src/ && cargo build --release && exec target/release/corpus 2> /logs/env_logger.log'
replay rust:80
ver rust in_ rust cargo --version; in_ rust sh -c 'cd /src && cargo tree --depth 1 --prefix none' | sed -n 's/^\([a-z_-]*\) v\([0-9.]*\).*/crate \1	\2/p' | grep -v corpus >> "$OUT/versions.tsv"
finish rust
