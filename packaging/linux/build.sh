#!/bin/sh
# Build the .deb and the .rpm.
#
#   packaging/linux/build.sh [OUTPUT_DIR]
#
# Needs cargo, and nfpm on PATH or in NFPM.  Builds `nav' itself, in release
# mode, for the machine it runs on.  Everything it writes lives under build/,
# which is gitignored.
#
# The colour schemes are compiled into the binary, so there is no asset tree
# to stage and none to lose on the way -- but an application that starts and
# then fails to theme is still the failure worth catching, so the assertions
# below ask the staged binary for its themes rather than trusting the build.
set -eu

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
cd "$ROOT"

OUT=${1:-build/pkg}
NFPM=${NFPM:-nfpm}
CARGO=${CARGO:-cargo}

# Named up front, the way the other failures below are named: a bare runner
# has no reason to carry either, and nfpm in particular is first needed after
# the whole release build, where a shell's `not found' lands a long way from
# the cause.  (Python's build also needed the `packaging' distribution for its
# version mapping; tools/native-version is std-only and built here by cargo.)
for tool in "$CARGO" "$NFPM"; do
    command -v "$tool" > /dev/null || {
        echo "build.sh: $tool is not installed (or not on PATH)." >&2
        case $tool in
            "$NFPM") echo "          Set NFPM=/path/to/nfpm, or put nfpm on PATH." >&2 ;;
        esac
        exit 1
    }
done

# The version Cargo actually builds, not one typed here twice.
SEMVER=$("$CARGO" pkgid -p navigator-fm | sed 's/.*[@#]//')
NAV_VERSION=$("$CARGO" run --quiet --locked -p native-version -- "$SEMVER")
NAV_RELEASE=${NAV_RELEASE:-1}

# nfpm takes Go's architecture names and translates them for each format:
# amd64 becomes amd64 in a .deb and x86_64 in an .rpm.
case $(uname -m) in
    x86_64) NAV_ARCH=amd64 ;;
    aarch64 | arm64) NAV_ARCH=arm64 ;;
    *) echo "build.sh: no package architecture for $(uname -m)" >&2; exit 1 ;;
esac
export NAV_VERSION NAV_RELEASE NAV_ARCH

echo "build.sh: $SEMVER -> $NAV_VERSION-$NAV_RELEASE ($NAV_ARCH)"

"$CARGO" build --quiet --release --locked -p navigator-fm
# Wherever this machine keeps its build output, which need not be ./target.
TARGET=$("$CARGO" metadata --format-version 1 --no-deps | sed 's/.*"target_directory":"\([^"]*\)".*/\1/')
BINARY="$TARGET/release/nav"

rm -rf build/root "$OUT"
mkdir -p build/root/usr/bin "$OUT"
# Stripped: the symbols are for a debugger, and a package is not one.
install -s -m 0755 "$BINARY" build/root/usr/bin/nav

# --- the assertions, in the order they would actually fail ----------------
themes=$(build/root/usr/bin/nav --list-themes | wc -l)
[ "$themes" -eq 11 ] || { echo "build.sh: expected 11 themes, the binary has $themes" >&2; exit 1; }

# The `depends' in nfpm.yaml name exactly these, so anything else linked in
# makes the package install on a system it cannot run on.
unexpected=$(ldd build/root/usr/bin/nav | awk '{print $1}' \
    | grep -Ev '^(linux-vdso|linux-gate)\.so|^/lib.*/ld-linux|^ld-linux|^lib(c|m|gcc_s|pthread|dl|rt)\.so' || true)
if [ -n "$unexpected" ]; then
    echo "build.sh: nav links more than nfpm.yaml declares:" >&2
    echo "$unexpected" >&2
    exit 1
fi

echo "build.sh: staged $(du -sh build/root/usr/bin/nav | cut -f1) in build/root"

# --- the packages ----------------------------------------------------------
for format in deb rpm; do
    "$NFPM" package -f packaging/linux/nfpm.yaml -p "$format" -t "$OUT"
done

ls -l "$OUT"
