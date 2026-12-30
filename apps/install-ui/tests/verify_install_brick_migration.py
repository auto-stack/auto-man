#!/usr/bin/env python3
"""ACS-15 Group 4 verification for `auto-man` (`installfp` -> `install-brick`).

Verifies:
  IB-01: Manifests (`pac.at`, `package.at`, `autonix-install-windows.json`), thin
         zero-duplication `FpInstallSearch` wrapper, preserved `auto.install/1`,
         and zero `.brick/*` leaks.
  IB-02: `apps/install-ui` itself compiles cleanly via `auto-ui-tool gen-vue`.
  IB-03: Canonical cross-repo consumer (`dep install_brick` + `InstallSearch`)
         passes `gen-vue` + headless Weston ACE.
  IB-04: Legacy cross-repo consumer (`dep installfp` + `FpInstallSearch`)
         passes `gen-vue` + headless Weston ACE.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

APP_ROOT = Path(__file__).resolve().parents[1]
REPO_ROOT = APP_ROOT.parents[1]
COMPONENTS = APP_ROOT / "src" / "front" / "components"


def find_auto_ui_tool() -> Path:
    env_bin = os.environ.get("AUTO_UI_TOOL") or os.environ.get("AUTO_UI_TOOL_BIN")
    if env_bin:
        p = Path(env_bin)
        if p.is_file():
            return p
        raise FileNotFoundError(f"AUTO_UI_TOOL not found: {p}")
    for candidate in (
        REPO_ROOT.parent / "auto-ui" / "target" / "release" / "auto-ui-tool",
        Path("/home/zpm/autostack/auto-ui/target/release/auto-ui-tool"),
        REPO_ROOT.parent / "auto-ui" / "target" / "debug" / "auto-ui-tool",
        Path("/home/zpm/autostack/auto-ui/target/debug/auto-ui-tool"),
    ):
        if candidate.is_file():
            return candidate
    found = shutil.which("auto-ui-tool")
    if found:
        return Path(found)
    raise FileNotFoundError("auto-ui-tool not found; set AUTO_UI_TOOL")


def check_ib01_manifests_wrappers_and_wire_safety() -> None:
    pac = (COMPONENTS / "pac.at").read_text(encoding="utf-8")
    pkg = (COMPONENTS / "package.at").read_text(encoding="utf-8")
    assert 'name: "install-brick"' in pac and 'version: "0.2.0"' in pac
    assert "package install-brick" in pkg and 'version: "0.2.0"' in pkg
    assert 'interface: "auto.install/1"' in pkg
    assert 'legacy_alias: "installfp"' in pkg
    assert '"InstallSearch"' in pkg and '"FpInstallSearch"' in pkg

    canon = (COMPONENTS / "install_search.at").read_text(encoding="utf-8")
    legacy = (COMPONENTS / "install_search_pack.at").read_text(encoding="utf-8")
    assert "widget InstallSearch" in canon
    assert "widget FpInstallSearch" in legacy
    assert "use install_search: InstallSearch" in legacy
    assert "InstallSearch(" in legacy
    assert "input (" not in legacy and "button (" not in legacy and "on {" not in legacy

    win_manifest = json.loads(
        (REPO_ROOT / "packaging" / "windows" / "autonix-install-windows.json").read_text(encoding="utf-8")
    )
    assert win_manifest["interface"] == "auto.install/1"
    assert win_manifest["brick"]["package"] == "install-brick"
    assert win_manifest["brick"]["dep_name"] == "install_brick"
    assert win_manifest["brick"]["legacy_alias"] == "installfp"
    assert win_manifest["brick"]["version"] == "0.2.0"
    assert "InstallSearch" in win_manifest["brick"]["exports"]
    assert "FpInstallSearch" in win_manifest["brick"]["exports"]

    bad_hits = []
    for p in [APP_ROOT / "pac.at", *APP_ROOT.joinpath("src").rglob("*.at")]:
        txt = p.read_text(encoding="utf-8", errors="ignore")
        for m in re.finditer(r"[a-zA-Z0-9_.-]+\.brick/\w+", txt):
            bad_hits.append(f"{p.relative_to(REPO_ROOT)}:{m.group(0)}")
    assert not bad_hits, f"forbidden .brick/* wire protocol found: {bad_hits}"
    print("PASS IB-01 manifests, thin FpInstallSearch wrapper, and auto.install/1 wire safety")


def run_gen_vue(tool: Path, project_dir: Path) -> Path:
    proc = subprocess.run([str(tool), "gen-vue", str(project_dir)], capture_output=True, text=True, timeout=180)
    if proc.returncode != 0:
        raise AssertionError(f"gen-vue failed on {project_dir} (rc={proc.returncode}):\n{proc.stderr[-1200:]}")
    out_dir = project_dir / "gen" / "front" / "vue"
    assert (out_dir / "src" / "App.vue").is_file(), f"missing App.vue in {out_dir}"
    return out_dir


def run_ace_smoke_if_weston(tool: Path, app_dir: Path, label: str) -> None:
    if not shutil.which("weston"):
        print(f"INFO {label} headless Weston not installed; ACE smoke skipped")
        return
    evidence = app_dir / "ace_evidence.json"
    proc = subprocess.run(
        [
            "bash",
            "-lc",
            f'set -euo pipefail; '
            f'RD=$(mktemp -d); export XDG_RUNTIME_DIR="$RD"; '
            f'weston --backend=headless-backend.so --socket=wayland-ib --width=800 --height=600 >/dev/null 2>&1 & WPID=$!; '
            f'trap "kill $WPID 2>/dev/null || true; rm -rf \\"$RD\\"" EXIT; '
            f'for i in $(seq 1 40); do [ -S "$RD/wayland-ib" ] && break; sleep 0.1; done; '
            f'export WAYLAND_DISPLAY=wayland-ib AUTO_UI_ENGINE=ace '
            f'AUTO_UI_EVIDENCE_PATH="{evidence}" '
            f'AUTO_UI_MIN_FRAMES=3 AUTO_UI_TICK_INTERVAL_MS=20 AUTO_UI_HOLD_MS=1500 AUTO_UI_INSTANCES=1; '
            f'cd "{app_dir}" && "{tool}" --internal-vm-exec-ace src/front/app.at',
        ],
        capture_output=True,
        text=True,
        timeout=30,
    )
    assert proc.returncode == 0, f"ACE headless boot failed for {label}: rc={proc.returncode} stderr={proc.stderr[-600:]}"
    assert evidence.is_file(), f"ACE evidence file missing for {label}"
    print(f"PASS {label} headless Weston ACE boot (evidence written)")


def check_ib02_self_gen_vue(tool: Path) -> None:
    out_dir = run_gen_vue(tool, APP_ROOT)
    for vue_name in ("InstallSearch.vue", "FpInstallSearch.vue"):
        assert (out_dir / "src" / "components" / vue_name).is_file(), f"missing {vue_name} in {out_dir}"
    print("PASS IB-02 auto-man/apps/install-ui gen-vue (InstallSearch.vue + FpInstallSearch.vue)")


def check_consumer(tool: Path, dep_name: str, mod_name: str, widget_name: str, label: str) -> None:
    with tempfile.TemporaryDirectory(prefix=f"acs15-{dep_name}-") as td:
        app_dir = Path(td) / "consumer"
        (app_dir / "src" / "front").mkdir(parents=True, exist_ok=True)
        (app_dir / "pac.at").write_text(
            f'name: "test_{dep_name}"\n'
            f'version: "0.1.0"\n'
            f'scene: "ui"\n'
            f'render: "vue"\n'
            f'title: "Test {dep_name}"\n'
            f'dep {dep_name} {{\n'
            f'    path: "{COMPONENTS.as_posix()}"\n'
            f'}}\n',
            encoding="utf-8",
        )
        (app_dir / "src" / "front" / "app.at").write_text(
            f'use {dep_name}.{mod_name}: {widget_name}\n\n'
            f'widget App {{\n'
            f'    msg {{ Ping }}\n'
            f'    model {{\n'
            f'        var seed str = "neovim"\n'
            f'    }}\n'
            f'    view {{\n'
            f'        col {{\n'
            f'            {widget_name}(query_seed: .seed) {{}}\n'
            f'        }}\n'
            f'    }}\n'
            f'    on {{\n'
            f'        .Ping -> {{ .seed = "git" }}\n'
            f'    }}\n'
            f'}}\n',
            encoding="utf-8",
        )
        out_dir = run_gen_vue(tool, app_dir)
        app_vue = (out_dir / "src" / "App.vue").read_text(encoding="utf-8")
        assert widget_name in app_vue, f"{widget_name} missing in generated App.vue"
        print(f"PASS {label} cross-repo gen-vue ({dep_name}.{mod_name}:{widget_name})")
        run_ace_smoke_if_weston(tool, app_dir, label)


def main() -> int:
    tool = find_auto_ui_tool()
    check_ib01_manifests_wrappers_and_wire_safety()
    check_ib02_self_gen_vue(tool)
    check_consumer(tool, "install_brick", "install_search", "InstallSearch", "IB-03")
    check_consumer(tool, "installfp", "install_search_pack", "FpInstallSearch", "IB-04")
    return 0


if __name__ == "__main__":
    sys.exit(main())
