"""
GUI (kairos-web) build tasks — KAIROS-T-0039 (A-0015: Leptos CSR via trunk).

`angreal web build` is the one entry point CI, the release image, and dev
flows share: it ensures the wasm32 target + trunk exist (cargo-native, no
Homebrew — trunk installs into target/tools/ unless already on PATH) and
runs `trunk build` in crates/kairos-web. `angreal web lint` is the
conventions grep from docs/gui-conventions.md (tokens only, no hardcoded
colors). `angreal web editor` builds the vendored Markdown editor again
(KAIROS-T-0903); `angreal test editor` tests it.
"""

import re
import shutil
import subprocess
import sys
from pathlib import Path

import angreal  # type: ignore

from utils import PROJECT_ROOT, TARGET_DIR

web = angreal.command_group(name="web", about="GUI (kairos-web) build commands")

WEB_CRATE = PROJECT_ROOT / "crates" / "kairos-web"
WEB_DIST = WEB_CRATE / "dist"
# KAIROS-T-0604: the cargo profile of the shipped bundle (workspace Cargo.toml).
WASM_PROFILE = "wasm-release"
# The largest .wasm the release build may write, in bytes. Raise it on purpose,
# in the same change that grows the bundle, with the reason in the commit.
WASM_BUDGET_FILE = WEB_CRATE / "wasm-size-budget"
TOOLS_ROOT = TARGET_DIR / "tools"
# KAIROS-T-0903: the source of vendor/editor.
EDITOR_DIR = WEB_CRATE / "editor"
# Pinned like the diesel CLI in task_db.py: upgrades are deliberate.
TRUNK_VERSION = "0.21.14"
WASM_TARGET = "wasm32-unknown-unknown"

# The docs/gui-conventions.md token rule: no raw colors anywhere in the
# GUI sources. Aurora tokens arrive as `token::*` constants or
# `var(--…)` CSS references, never as literals in this crate.
COLOR_LITERAL = re.compile(
    r"#[0-9a-fA-F]{3,8}\b|\brgba?\(|\bhsla?\(", re.IGNORECASE
)
LINT_GLOBS = ("src/**/*.rs", "*.css", "index.html")


def _ensure_wasm_target() -> int:
    """`rustup target add` is idempotent and quiet when already present."""
    result = subprocess.run(
        ["rustup", "target", "add", WASM_TARGET], cwd=str(PROJECT_ROOT)
    )
    return result.returncode


def _acquire_trunk():
    """Locate or install trunk (cargo-native, no Homebrew).

    Preference order (mirrors task_db.py's diesel acquisition):
    1. project-local install at target/tools/bin/trunk
    2. a `trunk` already on PATH
    3. `cargo install trunk` (pinned) into target/tools

    Returns the binary path, or None on failure.
    """
    local_trunk = TOOLS_ROOT / "bin" / "trunk"
    if local_trunk.exists():
        return str(local_trunk)

    path_trunk = shutil.which("trunk")
    if path_trunk:
        return path_trunk

    print(
        f"No trunk found; installing trunk {TRUNK_VERSION} into {TOOLS_ROOT} "
        f"via cargo (first run only; this takes a few minutes)..."
    )
    result = subprocess.run(
        [
            "cargo", "install", "trunk",
            "--version", TRUNK_VERSION,
            "--root", str(TOOLS_ROOT),
            "--locked",
        ],
        cwd=str(PROJECT_ROOT),
    )
    if result.returncode != 0:
        print("cargo install trunk failed", file=sys.stderr)
        return None
    return str(local_trunk) if local_trunk.exists() else None


def _check_wasm_budget():
    """Compare the release .wasm with crates/kairos-web/wasm-size-budget.

    Returns 0 when the bundle is within the budget, 1 when it is over it
    or when there is no bundle. The budget is a byte count on one line.
    """
    wasms = sorted(WEB_DIST.glob("*.wasm"))
    if not wasms:
        print(f"No .wasm in {WEB_DIST}", file=sys.stderr)
        return 1
    budget = int(WASM_BUDGET_FILE.read_text().strip())
    code = 0
    for wasm in wasms:
        size = wasm.stat().st_size
        verdict = "within" if size <= budget else "OVER"
        # flush: angreal exits without flushing stdout, so a failed check
        # lost this line in the CI log (KAIROS-T-0656).
        print(
            f"{wasm.name}: {size:,} bytes, {verdict} the budget of {budget:,} bytes ({WASM_BUDGET_FILE.name})",
            flush=True,
        )
        if size > budget:
            print(
                "The bundle is over its size budget. Make it smaller, or raise "
                f"{WASM_BUDGET_FILE} in the same change and say why in the commit.",
                file=sys.stderr,
            )
            code = 1
    return code


@web()
@angreal.command(
    name="build",
    about="build the Leptos CSR bundle (trunk) into crates/kairos-web/dist",
    tool=angreal.ToolDescription(
        """
        Build the kairos-web wasm bundle (KAIROS-T-0039, A-0015: Leptos
        CSR built with trunk). Ensures the wasm32-unknown-unknown target
        (rustup) and trunk itself (PATH, or a pinned cargo install into
        target/tools/ - no Homebrew), then runs `trunk build` in
        crates/kairos-web. Output: crates/kairos-web/dist/.

        Serving the result (docs/gui-conventions.md):
        - dev: run the server with KAIROS_WEB_DIST=crates/kairos-web/dist
        - release: rebuild kairos-server with `--features embed-web`
          after `angreal web build --release` (A-0013 single artifact)

        ## Examples
        ```
        angreal web build            # dev profile (fast, unoptimized)
        angreal web build --release  # the wasm-release profile + wasm-opt
        ```
        """,
        risk_level="safe",
    ),
)
@angreal.argument(
    name="release",
    long="release",
    takes_value=False,
    is_flag=True,
    help="the wasm-release profile (opt-level z, LTO, one codegen unit) + wasm-opt; what ships",
)
def build(release=False):
    """Ensure wasm tooling, then `trunk build` in crates/kairos-web."""
    exit_code = _ensure_wasm_target()
    if exit_code != 0:
        print("rustup target add wasm32-unknown-unknown failed", file=sys.stderr)
        return exit_code

    trunk = _acquire_trunk()
    if trunk is None:
        return 1

    cmd = [trunk, "build"]
    if release:
        # KAIROS-T-0604: the profile of the bundle lives in the workspace
        # Cargo.toml ([profile.wasm-release]); the dev build keeps the dev
        # profile, so iteration stays fast.
        cmd += ["--release", "--cargo-profile", WASM_PROFILE]
    print(f"Building kairos-web ({'release' if release else 'dev'} profile)...")
    result = subprocess.run(cmd, cwd=str(WEB_CRATE))
    if result.returncode != 0:
        print("trunk build failed", file=sys.stderr)
        return result.returncode
    print(f"GUI bundle written to {WEB_DIST}")
    if release:
        return _check_wasm_budget()
    return 0


@web()
@angreal.command(
    name="lint",
    about="conventions grep: no hardcoded colors in kairos-web (tokens only)",
    tool=angreal.ToolDescription(
        """
        The docs/gui-conventions.md token rule, mechanized: scan
        crates/kairos-web (src/**/*.rs, *.css, index.html) for raw color
        literals (#hex, rgb()/rgba(), hsl()/hsla()). Aurora Dark tokens
        must arrive as `token::*` constants or `var(--...)` references -
        never literals. Exit 0 when clean; non-zero listing offending
        lines otherwise. Read-only.
        """,
        risk_level="safe",
    ),
)
def lint():
    """Grep kairos-web sources for raw color literals."""
    offenders = []
    for glob in LINT_GLOBS:
        for path in sorted(WEB_CRATE.glob(glob)):
            for number, line in enumerate(
                path.read_text(encoding="utf-8").splitlines(), start=1
            ):
                if COLOR_LITERAL.search(line):
                    relative = path.relative_to(PROJECT_ROOT)
                    offenders.append(f"{relative}:{number}: {line.strip()}")
    if offenders:
        print(
            "hardcoded colors in kairos-web (use aurora tokens: `token::*` "
            "in Rust, `var(--…)` in CSS — docs/gui-conventions.md):",
            file=sys.stderr,
        )
        for offender in offenders:
            print(f"  {offender}", file=sys.stderr)
        return 1
    print("kairos-web token rule: clean (no raw color literals)")
    return 0


def install_editor_packages():
    """`npm ci` in the editor folder: the exact versions of its lock file.
    No install script runs: the build does not need one."""
    npm = shutil.which("npm")
    if not npm:
        print("npm not found: install Node 22 or later", file=sys.stderr)
        return 1
    return subprocess.run(
        [npm, "ci", "--ignore-scripts", "--no-audit", "--no-fund"], cwd=str(EDITOR_DIR)
    ).returncode


@web()
@angreal.command(
    name="editor",
    about="build the vendored Markdown editor (crates/kairos-web/vendor/editor)",
    tool=angreal.ToolDescription(
        """
        Bundle crates/kairos-web/editor (Milkdown and the code that keeps
        the untouched Markdown, KAIROS-T-0903) into
        crates/kairos-web/vendor/editor: the JavaScript, the CSS, the
        licence texts of the bundled packages and the README. Installs the
        exact npm versions of the lock file first. Needs Node 22 or later.

        ## When to use
        - After a change in crates/kairos-web/editor
        - `--check` in CI: writes nothing, and fails when a vendored file is
          not what the source gives

        ## Examples
        ```
        angreal web editor
        angreal web editor --check
        ```
        """,
        risk_level="safe",
    ),
)
@angreal.argument(
    name="check",
    long="check",
    takes_value=False,
    is_flag=True,
    help="write nothing; fail when a vendored file is not what the source gives",
)
def editor(check=False):
    """Build the vendored editor, or compare it with its source."""
    exit_code = install_editor_packages()
    if exit_code != 0:
        return exit_code
    command = ["node", "scripts/build.mjs"] + (["--check"] if check else [])
    return subprocess.run(command, cwd=str(EDITOR_DIR)).returncode
