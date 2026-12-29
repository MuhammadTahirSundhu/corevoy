#!/bin/bash
# net.sh: two PCs in two homes, each behind a router with NAT, and a small "internet" with a relay.
# Only network namespaces of THIS machine are used (a throw-away virtual machine), run with sudo.
#   pcA 192.168.1.10 - natA 203.0.113.1 \                        / relay 203.0.113.10 (TCP 443, UDP 7842)
#   pcB 192.168.2.10 - natB 203.0.113.2 -- inet (a plain switch) -
#   natC 203.0.113.3 (LAN 10.20.0.0/24) = the phone hotspot that pcA can change to
# up [same] [sym]      same: both homes use 192.168.1.0/24 and the same address .10; sym: both routers give every target a new port
# fault <what>         see below;  heal: take all faults away;  move hot|home: pcA changes its network;  down
set -e
I=203.0.113
at() { ip netns exec "$@"; }
router() { # name public-ip lan-prefix pc sym lanif
 local n=$1 w=$2 l=$3 pc=$4 m=masquerade; [ -n "$5" ] && m="masquerade random,fully-random"
 ip netns add $n
 ip link add w$n type veth peer name wan netns $n; ip link set w$n netns inet; at inet ip link set w$n master br0 up
 ip link add l$n type veth peer name lan netns $n; ip link set l$n netns $pc; at $pc ip link set l$n name $6
 at $n ip link set lo up; at $n ip addr add $w/24 dev wan; at $n ip link set wan up; at $n ip addr add $l.1/24 dev lan; at $n ip link set lan up
 at $n sysctl -qw net.ipv4.ip_forward=1
 at $n nft -f - <<X
table inet nat {
 chain c_out { type nat hook postrouting priority 100; oifname "wan" $m; }
 chain c_through { type filter hook forward priority 0; policy drop; ct state established,related accept; iifname "lan" oifname "wan" accept; }
 chain c_in { type filter hook input priority 0; policy drop; iifname "lan" accept; iifname "lo" accept; }
}
X
}
up() {
 local lb=192.168.2 sym=; for a in "$@"; do [ $a = same ] && lb=192.168.1; [ $a = sym ] && sym=1; done
 ip netns add inet; at inet ip link add br0 type bridge; at inet ip link set br0 up
 for n in relay pcA pcB; do ip netns add $n; at $n ip link set lo up; done
 ip link add wrelay type veth peer name wan netns relay; ip link set wrelay netns inet; at inet ip link set wrelay master br0 up
 at relay ip addr add $I.10/24 dev wan; at relay ip link set wan up
 router natA $I.1 192.168.1 pcA "$sym" eth0; router natB $I.2 $lb pcB "$sym" eth0; router natC $I.3 10.20.0 pcA "$sym" eth1
 for p in "pcA 192.168.1" "pcB $lb"; do set -- $p; at $1 ip addr add $2.10/24 dev eth0; at $1 ip link set eth0 up; at $1 ip route add default via $2.1; done
 for n in pcA pcB; do mkdir -p /etc/netns/$n; echo "nameserver $I.53" > /etc/netns/$n/resolv.conf; echo "127.0.0.1 localhost $(hostname)" > /etc/netns/$n/hosts; done
}
down() { ip link del world 2>/dev/null || true; nft delete table ip natworld 2>/dev/null || true; for n in pcA pcB natA natB natC relay inet; do ip netns del $n 2>/dev/null || true; done; }
rule() { # router, rule text: dropped on the way through, with or without a known connection
 at $1 nft "add table inet fault; add chain inet fault drops { type filter hook forward priority -10; }; add rule inet fault drops $2"; }
fault() { case $1 in
 direct) rule natA "ip daddr {$I.2,$I.3} meta l4proto udp drop"; rule natA "ip saddr {$I.2,$I.3} meta l4proto udp drop"; rule natB "ip daddr {$I.1,$I.3} meta l4proto udp drop"; rule natB "ip saddr {$I.1,$I.3} meta l4proto udp drop";;
 udpA) rule natA "meta l4proto udp drop";;                     # one strict network (hotel, office)
 udp) for n in natA natB; do rule $n "meta l4proto udp drop"; done;;
 udpworld) for n in natA natB; do rule $n "meta l4proto udp udp dport != 53 udp sport != 53 drop"; done;;  # as in a strict office, names can be looked up
 cutA) rule natA "drop";;                                      # the internet of A is gone, the cable is in
 plugA) at pcA ip link set eth0 down;;                         # the cable or the Wi-Fi of A is gone
 noinet) rule natA "drop"; rule natB "drop";;
 line) # line <mbit> <ms one way> <loss %>: each way, at both routers, for all traffic
   for n in natA natB; do at $n tc qdisc replace dev wan root netem rate $2mbit delay $3ms loss $4% limit 400; done;;
 relay) pkill -f "/nat/iroh-relay --config" || true;;
 *) echo "? $1"; exit 1;; esac; }
heal() { for n in natA natB natC; do at $n nft delete table inet fault 2>/dev/null || true; at $n tc qdisc del dev wan root 2>/dev/null || true; done
 at pcA ip link set eth0 up; at pcA ip route replace default via 192.168.1.1 2>/dev/null || true; }
move() { case $1 in
 hot) at pcA ip link set eth0 down; at pcA ip addr replace 10.20.0.10/24 dev eth1; at pcA ip link set eth1 up; at pcA ip route replace default via 10.20.0.1;;
 home) at pcA ip link set eth1 down; at pcA ip addr flush dev eth1; at pcA ip link set eth0 up; at pcA ip route replace default via 192.168.1.1;; esac; }
world() { # the homes also reach the real internet, by this machine: only for the case with the public relay
 ip link add wworld type veth peer name world; ip link set wworld netns inet; at inet ip link set wworld master br0 up; ip addr add $I.254/24 dev world; ip link set world up
 sysctl -qw net.ipv4.ip_forward=1; nft 'add table ip natworld; add chain ip natworld p { type nat hook postrouting priority 100; }; add rule ip natworld p ip saddr 203.0.113.0/24 oifname != "world" masquerade'
 for n in natA natB; do at $n ip route replace default via $I.254; done; for n in pcA pcB; do echo "nameserver 10.0.2.3" > /etc/netns/$n/resolv.conf; done; }
bytes() { at inet cat /sys/class/net/w$1/statistics/{rx,tx}_bytes | paste -sd' '; } # sent and got by that router
c=$1; shift; $c "$@"
