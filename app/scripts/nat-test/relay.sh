#!/bin/bash
# relay.sh: the relay of the test (iroh-relay --features server), in its own namespace, with a certificate of its own.
cd ~/nat; mkdir -p cert
[ -s cert/r.key ] || { cd cert
 openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -keyout ca.key -out ca.pem -days 30 -subj "/CN=test CA" -addext basicConstraints=critical,CA:TRUE 2>/dev/null
 openssl req -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -keyout k.sec1 -out r.csr -subj "/CN=relay" 2>/dev/null
 openssl x509 -req -in r.csr -CA ca.pem -CAkey ca.key -CAcreateserial -days 30 -out r.pem -extfile <(echo "subjectAltName=IP:203.0.113.10") 2>/dev/null
 openssl pkcs8 -topk8 -nocrypt -in k.sec1 -out r.key; openssl x509 -in ca.pem -outform der -out ca.der; cd ..; }
cat > relay.toml <<X
enable_relay = true
http_bind_addr = "0.0.0.0:80"
enable_quic_addr_discovery = true
enable_metrics = false
[tls]
https_bind_addr = "0.0.0.0:443"
quic_bind_addr = "0.0.0.0:7842"
hostname = "203.0.113.10"
cert_mode = "Manual"
manual_cert_path = "$HOME/nat/cert/r.pem"
manual_key_path = "$HOME/nat/cert/r.key"
X
RUST_LOG=info setsid sudo --preserve-env=RUST_LOG ip netns exec relay ~/nat/iroh-relay --config-path ~/nat/relay.toml >relay.out 2>&1 </dev/null &
sleep 1.5; sudo ip netns exec relay ss -lntu | grep -cE ':(443|7842|80) '
