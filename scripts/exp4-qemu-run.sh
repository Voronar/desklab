#!/usr/bin/env bash
# Exp 4 on QEMU: the Exp 4 rootfs (build/exp4/rootfs.ext4, made by
# scripts/exp4-build.sh), the Exp 3 QEMU setup unchanged.
#   CASES=card,card-mods,render FRAMES=120 scripts/exp4-qemu-run.sh [tag]
# VIEWER=1 (default): show the frames in desklab-viewer.
# VIEWER=check: dlp-check reads every frame back; the guest prints CRCs (AR24)
#   and the two are compared.
# VIEWER=none: no consumer (the guest paces itself).
# SIZE=WxH (default 1920x1080). TIMEOUT=s (default 300).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
x=$root/build/exp4
tag=${1:-k-$(date +%H%M%S)}
cases=${CASES:-card,card-mods,render} frames=${FRAMES:-120} size=${SIZE:-1920x1080}
viewer=${VIEWER:-1}
check=0; [ "$viewer" = check ] && check=1
logs=$x/logs; mkdir -p "$logs"
sock=$x/nvgpu.sock
psock=$x/present.sock
backend=$root/build/target/release/vhost-user-nvgpu
qemu=$root/build/qemu/qemu-system-x86_64
kernel=$root/build/kernel/linux-7.2.15/vmlinux
for f in "$backend" "$qemu" "$kernel" "$x/rootfs.ext4"; do
  [ -e "$f" ] || { echo "missing $f" >&2; exit 1; }
done
rm -f "$sock" "$psock"
RUST_LOG=${RUST_LOG:-info} "$backend" --socket "$sock" --present-socket "$psock" > "$logs/$tag.backend.log" 2>&1 &
bpid=$!
cpid=
trap 'kill $bpid $cpid 2>/dev/null || true' EXIT
for _ in $(seq 50); do [ -S "$sock" ] && [ -S "$psock" ] && break; sleep 0.1; done
[ -S "$psock" ] || { echo "backend never created its sockets" >&2; cat "$logs/$tag.backend.log" >&2; exit 1; }
ncases=$(echo "$cases" | tr ',' '\n' | grep -c -v -e drminfo -e shell || true)
case $viewer in
  none) sleep infinity & ;;
  check) "$root/build/exp2/dlp-check" "$psock" $((ncases * frames)) > "$logs/$tag.check.txt" 2>&1 & ;;
  *) "$root/build/target-viewer/release/desklab-viewer" "$psock" --log "$logs/$tag.csv" > "$logs/$tag.viewer.txt" 2>&1 & ;;
esac
cpid=$!
timeout "${TIMEOUT:-300}" "$qemu" \
  -machine q35,memory-backend=mem -accel kvm,honor-guest-pat=on \
  -cpu host -smp 2 -m 2G \
  -object memory-backend-memfd,id=mem,size=2G,share=on \
  -kernel "$kernel" \
  -append "console=ttyS0 root=/dev/vda rw init=/opt/nvgpu/probe.sh exp4.cases=$cases exp4.frames=$frames exp4.check=$check exp4.size=$size exp4.secs=${SECS:-20} exp4.clients=${CLIENTS:-egl,vk,term} ${KARGS:-}" \
  -drive file="$x/rootfs.ext4",format=raw,if=virtio \
  -chardev socket,id=nv,path="$sock" \
  -device vhost-user-test-device-pci,virtio-id=45,num_vqs=2,vq_size=256,config_size=4024,chardev=nv \
  -display none -serial file:"$logs/$tag.console.log" -monitor none -no-reboot \
  > "$logs/$tag.qemu.log" 2>&1 || echo "qemu exit: $?"
sleep 1
kill -INT $cpid 2>/dev/null || true; sleep 0.5
[ -s "$logs/$tag.qemu.log" ] && { echo "--- qemu:"; head -20 "$logs/$tag.qemu.log"; }
grep -a -v 'seq [0-9]* buffer [0-9]* crc\|EGL client extensions\|EGL display extensions' "$logs/$tag.console.log" |
  grep -a "GUEST:\|gbmprobe\|virtio-gpu-nv\|BUG\|WARN\|Oops" | grep -v 'registered\|^\[.*GUEST: kernel' || tail -40 "$logs/$tag.console.log"
echo "backend exports: $(grep -a -c 'exported owner' "$logs/$tag.backend.log" || true)"
case $viewer in
  1) cat "$logs/$tag.viewer.txt" ;;
  check) "$root/scripts/exp2-crc-compare.sh" "$logs/$tag.console.log" "$logs/$tag.check.txt" ;;
esac
echo "logs: $logs/$tag.*"
