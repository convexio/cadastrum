#!/bin/sh
# Writes the deterministic OCI layer for convexio/cadastrum-docs (docs.cadastrum.dev) to $1.
set -eu
out="$1"
site="$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)"
build="${CADASTRUM_BUILD_DIR:-$site/build}"
test -s "$build/index.html"

root="$(mktemp -d)"
trap 'rm -rf "$root"' EXIT
mkdir -p "$root/etc/nginx/conf.d" "$root/usr/share/nginx"
cp "$site/image/nginx.conf" "$root/etc/nginx/conf.d/default.conf"
chmod 0644 "$root/etc/nginx/conf.d/default.conf"
chmod -R u=rwX,go=rX "$root/usr"
mkdir -p "$(dirname -- "$out")"

# Prefer GNU tar (Linux CI and macOS with gnu-tar) for exact parity; fall back to
# deterministic Python PAX tar on BSD/macOS hosts without gtar.
gnu_tar=""
if tar --version 2>/dev/null | grep -q 'GNU tar'; then
	gnu_tar="tar"
elif command -v gtar >/dev/null 2>&1; then
	gnu_tar="gtar"
fi

if [ -n "$gnu_tar" ]; then
	tar_common() {
		"$gnu_tar" --sort=name --mtime=@0 --numeric-owner --format=posix \
			--pax-option=delete=atime,delete=ctime --owner=0 --group=0 --mode='u=rwX,go=rX' "$@"
	}
	tar_common -C "$root" -cf "$out" etc usr
	tar_common -C "$build" --transform='s,^\.\(/\|$\),usr/share/nginx/docs\1,' -rf "$out" .
else
	python3 - "$out" "$root" "$build" <<'PY'
import os
import sys
import tarfile

out_path, root_dir, build_dir = sys.argv[1], sys.argv[2], sys.argv[3]

def add_tree(tf, src_dir, arc_prefix):
	entries = []
	for dirpath, dirnames, filenames in os.walk(src_dir):
		dirnames.sort()
		filenames.sort()
		rel_dir = os.path.relpath(dirpath, src_dir)
		if rel_dir == '.':
			arc_dir = arc_prefix
		else:
			arc_dir = f"{arc_prefix}/{rel_dir}" if arc_prefix else rel_dir
		if arc_dir:
			entries.append((dirpath, arc_dir, True))
		for fn in filenames:
			full = os.path.join(dirpath, fn)
			arc = f"{arc_dir}/{fn}" if arc_dir else fn
			entries.append((full, arc, False))
	entries.sort(key=lambda item: item[1])
	for full, arc, is_dir in entries:
		ti = tarfile.TarInfo(name=arc)
		ti.mtime = 0
		ti.uid = 0
		ti.gid = 0
		ti.uname = ""
		ti.gname = ""
		if is_dir:
			ti.type = tarfile.DIRTYPE
			ti.mode = 0o755
			tf.addfile(ti)
		else:
			st = os.stat(full)
			ti.type = tarfile.REGTYPE
			ti.size = st.st_size
			ti.mode = 0o755 if (st.st_mode & 0o111) else 0o644
			with open(full, "rb") as fh:
				tf.addfile(ti, fh)

with tarfile.open(out_path, "w", format=tarfile.PAX_FORMAT) as tf:
	add_tree(tf, os.path.join(root_dir, "etc"), "etc")
	add_tree(tf, os.path.join(root_dir, "usr"), "usr")
	add_tree(tf, build_dir, "usr/share/nginx/docs")
PY
fi

if command -v sha256sum >/dev/null 2>&1; then
	digest="$(sha256sum "$out" | cut -d' ' -f1)"
else
	digest="$(shasum -a 256 "$out" | cut -d' ' -f1)"
fi
printf 'Layer %s: %s\n' "$out" "$digest"
