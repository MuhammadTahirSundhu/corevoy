#!/bin/bash
# Build the test copy. The only change to the product: extra trust for the test relay's own certificate.
source ~/.cargo/env 2>/dev/null
cd ~/nat/src
python3 - <<'P'
import re
p='crates/net/src/net.rs'; s=open(p,newline='').read()
k="        b = match at {"; assert s.count(k)==1
s=s.replace(k,'        if let Some(c) = std::env::var_os("NAT_TEST_CA").and_then(|p| std::fs::read(p).ok()) { b = b.ca_tls_config(iroh::tls::CaTlsConfig::custom_roots([c.into()])); }\n'+k)
open(p,'w',newline='').write(s)
P
grep -n "NAT_TEST_CA" crates/net/src/net.rs | cut -c1-80; grep -n members Cargo.toml
export CARGO_TARGET_DIR=~/nat/target PS_GUEST_BIN=~/corevoy/target/linux/x86_64-unknown-linux-musl/release/ps-guest
cargo build --release -p ps-daemon --features ps-daemon/fake -p ps-cli > ~/nat/build.log 2>&1; echo "app $?"; grep -E "^error" -A6 ~/nat/build.log | head -40; tail -3 ~/nat/build.log
ls -la ~/nat/target/release | grep rwx | head; ls -la ~/nat/relay/bin
