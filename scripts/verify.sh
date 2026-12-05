#!/usr/bin/env bash
# Run the repository gates for the host platform, the same set the pre-commit
# hook and CI run. Extra modes cover the slower suites without changing the
# default path.
set -euo pipefail

cd "$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

usage() {
    cat <<'EOF'
Usage: scripts/verify.sh [mode]

Modes:
  quick        fmt, source rules, architecture, clippy and library tests (default)
  full         quick, then every test target for the host packages
  test NAME    one test by name across the host packages
  Also accepted with a leading `--`: --quick, --full, --test NAME.
  cross        core cross-compile checks and the dependency-isolation check
  e2e          macOS end-to-end harness (macOS hosts only)
  perf         macOS performance A/B against the merge base (macOS hosts only)

The host package set is selected here, so no caller has to remember that the
platform adapters only compile on their own OS.
EOF
}

case "$(uname -s)" in
    Darwin*) HOST_PACKAGES=(-p agent-desktop-core -p agent-desktop-macos -p agent-desktop -p agent-desktop-ffi) ;;
    MINGW* | MSYS* | CYGWIN* | Windows_NT) HOST_PACKAGES=(-p agent-desktop-core -p agent-desktop-windows -p agent-desktop -p agent-desktop-ffi) ;;
    Linux*) HOST_PACKAGES=(-p agent-desktop-core -p agent-desktop-linux -p agent-desktop -p agent-desktop-ffi) ;;
    *)
        printf 'verify: unrecognised host, scoping to the platform-neutral crates\n' >&2
        HOST_PACKAGES=(-p agent-desktop-core -p agent-desktop -p agent-desktop-ffi)
        ;;
esac

run() {
    printf '\n▶ %s\n' "$1"
    shift
    "$@"
}

quick() {
    run "Rust source rules" scripts/check-rust-file-size.sh
    run "Architecture boundaries" scripts/check-architecture.sh
    run "Policy lane separation" scripts/check-policy-separation.sh
    run "No application names in runtime source" scripts/check-no-app-names.sh
    run "stale_ref constructors take only ref ids" scripts/check-stale-ref-constructor-misuse.sh
    run "CI workflow and cache hygiene" scripts/check-ci-hygiene.sh
    run "cargo fmt --all -- --check" cargo fmt --all -- --check
    run "cargo clippy ${HOST_PACKAGES[*]} --all-targets" cargo clippy "${HOST_PACKAGES[@]}" --all-targets -- -D warnings
    run "cargo test --lib" scripts/cargo-test-isolated-home.sh test "${HOST_PACKAGES[@]}" --lib
}

mode="${1:-quick}"
case "$mode" in
    quick | --quick)
        quick
        ;;
    full | --full)
        quick
        run "every host test target" scripts/cargo-test-isolated-home.sh test "${HOST_PACKAGES[@]}"
        ;;
    test | --test)
        if [ "$#" -lt 2 ]; then
            usage >&2
            exit 2
        fi
        shift
        run "cargo test $*" scripts/cargo-test-isolated-home.sh test "${HOST_PACKAGES[@]}" "$@"
        ;;
    cross)
        run "core cross-compiles to Windows" cargo check -p agent-desktop-core --all-targets --target x86_64-pc-windows-msvc
        run "core cross-compiles to Linux" cargo check -p agent-desktop-core --all-targets --target x86_64-unknown-linux-gnu
        if cargo tree -p agent-desktop-core | grep -E 'agent-desktop-(macos|windows|linux)' >/dev/null; then
            printf 'verify: core depends on a platform crate\n' >&2
            exit 1
        fi
        printf 'verify: core isolation holds\n'
        ;;
    e2e | perf)
        if [ "$(uname -s)" != "Darwin" ]; then
            printf 'verify: %s mode runs on macOS only\n' "$mode" >&2
            exit 2
        fi
        if [ "$mode" = "e2e" ]; then
            run "macOS end-to-end" env AGENT_DESKTOP_E2E_EXCLUSIVE=1 bash tests/e2e/run.sh
        else
            run "performance A/B" bash scripts/perf-baseline-compare.sh
        fi
        ;;
    -h | --help | help)
        usage
        exit 0
        ;;
    *)
        usage >&2
        exit 2
        ;;
esac

printf '\n✓ verify: %s passed\n' "$mode"
