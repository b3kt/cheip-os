#!/bin/sh
# Add the tissot kernel patches (front camera) and config to pmaports'
# linux-postmarketos-qcom-msm8953 before pmbootstrap builds.
# Usage: prepare-aports.sh <pmaports-dir> <repo-dir>
set -eu
PMA="$1"; DEV="$2/devices/xiaomi-tissot"
KDIR=$(find "$PMA/device" -maxdepth 2 -type d -name linux-postmarketos-qcom-msm8953 | head -n 1)
[ -n "$KDIR" ] || { echo "prepare-aports: linux-postmarketos-qcom-msm8953 not found in $PMA/device" >&2; exit 1; }

# a shell built from this branch must replace the released one on a phone
sed -i 's/^pkgrel=.*/pkgrel=1/' "$PMA/cheip/cheip-shell/APKBUILD"

cp "$DEV"/kernel/*.patch "$KDIR/"
CFG="$KDIR/config-postmarketos-qcom-msm8953.aarch64"
[ -f "$CFG" ] || { echo "prepare-aports: $CFG not found" >&2; exit 1; }
while IFS= read -r line; do
	case "$line" in ""|\#*) continue ;; esac
	key=${line%%=*}
	sed -i "/^# $key is not set$/d; /^$key=/d" "$CFG"
done < "$DEV/kernel/config-additions"
cat "$DEV/kernel/config-additions" >> "$CFG"

PATCHES=$(cd "$DEV/kernel" && ls *.patch | sed 's/^/\t/')
python3 - "$KDIR/APKBUILD" "$PATCHES" <<'PY'
import re, sys
a, patches = sys.argv[1], sys.argv[2]
t = open(a).read()
# pkgrel + 1, so pmbootstrap builds this one instead of taking the mirror's
t, n = re.subn(r'^pkgrel=(\d+)', lambda m: f"pkgrel={int(m.group(1)) + 1}", t, count=1, flags=re.M)
t, m = re.subn(r'(config-\S*\.aarch64\n)', lambda x: x.group(1) + patches + "\n", t, count=1)
if not (n and m):
    sys.exit("prepare-aports: the kernel APKBUILD is not in the expected form")
t = re.sub(r'sha512sums="[^"]*"', 'sha512sums=""', t, flags=re.S)
open(a, "w").write(t)
PY

# the chroot takes its channel (edge, or systemd-edge) from the device and UI:
# set them first, or the build's later steps refuse the chroot made here
pmbootstrap config device qcom-msm8953
pmbootstrap config ui cheip
# the kernel source is a big download: try twice, and show why it failed
pmbootstrap checksum linux-postmarketos-qcom-msm8953 || { sleep 60; pmbootstrap checksum linux-postmarketos-qcom-msm8953; } ||
	{ tail -n 80 "$(pmbootstrap config work)/log.txt"; exit 1; }
echo "prepared: $KDIR"
