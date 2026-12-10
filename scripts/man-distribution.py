#!/usr/bin/env python3
"""PLAN-832 independent clone, relocation, install, and failure-recovery gate."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

MAN = Path(__file__).resolve().parent.parent
GROUP = MAN.parent
LANG = GROUP / "auto-lang"
UI = GROUP / "auto-ui"
DOWN = GROUP / "auto-down"
GET = GROUP / "auto-get"
FIXED = {
    "auto-man": "a8373e660f47ce1c0e90722c5240359155b81409",
    "auto-lang": "b69da4dde32d1e7226f836e4086c3ebe03ad7ba1",
    "auto-ui": "e4aa3daf0454edc9bd70ab654d2ba410207e8287",
    "auto-down": "c39ac7f9dacdc769fc4a5ad3b98ec896240b28e8",
    "auto-get": "65386ea909bf4bbbe01396568c9d276e7920e182",
}
SCRUB = {
    "AUTO_LANG_ROOT", "AUTO_MAN_ROOT", "AUTO_UI_ROOT", "AUTO_DOWN_ROOT",
    "AUTO_UI_TOOL_BIN", "AUTO_RUST_WORKSPACE", "AUTO_LANG_CRATE",
    "AUTO_DELIVERY_SOURCE_ROOT", "AUTO_UI_SOURCE_ROOT", "CARGO_TARGET_DIR",
    "RUSTC_WRAPPER", "TE_CHILD_BIN", "AUTO_TE_CHILD_BIN",
    "AUTO_BLUEPRINTS_ROOT", "CARGO_MANIFEST_DIR",
}


def exe(name: str) -> str:
    return name + (".exe" if os.name == "nt" else "")


def env(extra: dict[str, str] | None = None) -> dict[str, str]:
    result = {k: v for k, v in os.environ.items() if k not in SCRUB}
    if extra:
        result.update(extra)
    return result


def head(root: Path) -> str:
    return subprocess.check_output(["git", "-C", str(root), "rev-parse", "HEAD"], text=True).strip()


def sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


class Gate:
    def __init__(self, scratch: Path):
        self.scratch = scratch
        self.scratch.mkdir(parents=True)
        (self.scratch / ".plan832-scratch").write_text("owned verification scratch\n")
        self.receipt = {
            "schema": "man-distribution/1", "plan": "PLAN-832",
            "expected_sources": FIXED, "actual_sources": {}, "cases": [],
        }
        self.out = self.scratch / "distribution-receipt.json"

    def log(self, case: str, message: str) -> None:
        print(f"[{case}] {message}", flush=True)

    def run(self, case: str, cmd: list[str], cwd: Path, extra: dict[str, str] | None = None,
            timeout: int = 7200, expect: tuple[int, ...] = (0,)) -> subprocess.CompletedProcess:
        self.log(case, "$ " + " ".join(str(c) for c in cmd))
        start = time.monotonic()
        proc = subprocess.run(cmd, cwd=str(cwd), env=env(extra), capture_output=True,
                              text=True, encoding="utf-8", errors="replace", timeout=timeout)
        log = self.scratch / "logs" / f"{case}.log"
        log.parent.mkdir(exist_ok=True)
        log.write_text(proc.stdout + "\n--- stderr ---\n" + proc.stderr, encoding="utf-8")
        if proc.returncode not in expect:
            raise RuntimeError(f"{case}: exit {proc.returncode}, expected {expect}; log={log}")
        self.log(case, f"exit={proc.returncode} ({time.monotonic() - start:.1f}s)")
        return proc

    def case(self, case_id: str, fn) -> None:
        try:
            detail = fn() or "pass"
            self.receipt["cases"].append({"id": case_id, "status": "pass", "detail": detail})
            self.log(case_id, f"PASS {detail}")
            self.write()
        except Exception as exc:
            self.receipt["cases"].append({"id": case_id, "status": "fail", "detail": str(exc)})
            self.write()
            raise

    def write(self) -> None:
        summary = {"pass": sum(c["status"] == "pass" for c in self.receipt["cases"]),
                   "fail": sum(c["status"] == "fail" for c in self.receipt["cases"])}
        self.receipt["summary"] = summary
        self.out.write_text(json.dumps(self.receipt, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--scratch", type=Path,
                        default=GROUP.parent / f"m{os.getpid()}")
    args = parser.parse_args(argv)
    FIXED["auto-man"] = head(MAN)
    FIXED["auto-lang"] = head(LANG)
    gate = Gate(args.scratch.resolve())
    try:
        gate.case("SRC-1-clone", lambda: clone(gate))
        gate.case("DST-1-fresh-lock", lambda: fresh_lock(gate))
        gate.case("DST-2-core-locked-build", lambda: core_build(gate))
        gate.case("DST-3-full-install", lambda: full_install(gate))
        gate.case("DST-4-third-party-consumer", lambda: third_party(gate))
        gate.case("DST-5-installed-ui-build", lambda: installed_ui(gate))
        gate.case("DST-6-relocate", lambda: relocate(gate))
        gate.case("DST-7-upgrade-backup", lambda: upgrade_backup(gate))
        gate.case("FLR-1-unmanaged-preserved", lambda: unmanaged(gate))
        gate.case("FLR-2-prepare-failure", lambda: failure(gate, "prepare"))
        gate.case("FLR-3-half-install-recovery", lambda: failure(gate, "swap"))
        gate.case("FLR-4-tamper-detection", lambda: tamper(gate))
        gate.case("FLR-5-missing-tool-no-side-effect", lambda: missing_tool(gate))
        gate.case("FLR-6-recovery-green", lambda: recovery(gate))
    except Exception as exc:
        print(f"man-distribution: {exc}", file=sys.stderr)
        print(f"receipt={gate.out}", file=sys.stderr)
        return 2
    print(f"PASS all {len(gate.receipt['cases'])} cases; receipt={gate.out}")
    return 0


def clone(gate: Gate) -> str:
    group = gate.scratch / "grp-a"
    group.mkdir()
    for name, src in (("auto-man", MAN), ("auto-lang", LANG), ("auto-ui", UI),
                      ("auto-down", DOWN), ("auto-get", GET)):
        gate.run("clone", ["git", "clone", "--quiet", "--local", str(src), str(group / name)], gate.scratch, timeout=600)
        if name == "auto-get":
            gate.run("pin-auto-get", ["git", "checkout", "--quiet", "--detach", FIXED[name]],
                     group / name)
        actual = head(group / name)
        if actual != FIXED[name]:
            raise RuntimeError(f"{name} clone HEAD {actual} != fixed {FIXED[name]}")
        gate.receipt["actual_sources"][name] = actual
    core_group = gate.scratch / "grp-core"
    core_group.mkdir()
    for name in ("auto-man", "auto-lang", "auto-get"):
        gate.run("clone-core", ["git", "clone", "--quiet", "--local", str(group / name),
                                str(core_group / name)], gate.scratch, timeout=600)
    if (core_group / "auto-ui").exists() or (core_group / "auto-down").exists():
        raise RuntimeError("Core clone must not contain UI/down sources")
    return "Full and isolated Core source groups match fixed commits"


def fresh_lock(gate: Gate) -> str:
    root = gate.scratch / "grp-a/auto-man"
    (root / "Cargo.lock").unlink()
    gate.run("fresh-lock", ["cargo", "generate-lockfile"], root, timeout=1800)
    core = gate.scratch / "grp-core/auto-man"
    (core / "core/Cargo.lock").unlink()
    gate.run("fresh-core-lock", ["cargo", "generate-lockfile", "--manifest-path", "core/Cargo.toml"],
             core, timeout=1800)
    return "fresh full and Core locks regenerated in their own workspaces"


def core_build(gate: Gate) -> str:
    root = gate.scratch / "grp-core/auto-man"
    gate.run("core-locked-build", ["cargo", "build", "--locked", "--manifest-path", "core/Cargo.toml",
                                  "-p", "auto", "--no-default-features", "--features", "core"], root)
    for edges in ("normal,build", "normal,build,dev"):
        tree = gate.run("core-tree", ["cargo", "tree", "--locked", "--manifest-path", "core/Cargo.toml",
                                      "--edges", edges, "--prefix", "none"], root).stdout
        if any(line.startswith(("auto-ui", "shell-pack", "iced", "auto-lang v", "auto-man v"))
               for line in tree.splitlines()):
            raise RuntimeError(f"forbidden UI/compat package in Core {edges} closure")
    install = gate.scratch / "install-core"
    gate.run("core-install", ["python", "scripts/man-install.py", "install", "--profile", "core",
                              "--install-root", str(install)], root)
    gate.run("core-verify", ["python", "scripts/man-install.py", "verify", "--install-root",
                             str(install), "--profile", "core"], root)
    gate.run("core-sdk-check", ["cargo", "check", "--locked", "--manifest-path",
                                str(install / "sdk/Cargo.toml"), "--no-default-features", "--features", "core"],
             gate.scratch)
    probe = gate.scratch / "core-probe.at"
    probe.write_text('fn main() {\n    print("core-independent-ok")\n}\n', encoding="utf-8")
    result = gate.run("core-installed-run", [str(install / exe("auto")), str(probe)], gate.scratch)
    if "core-independent-ok" not in result.stdout:
        raise RuntimeError("independent Core install failed to execute language script")
    denied = gate.run("core-ui-denied", [str(install / exe("auto")), "ui", "list"], gate.scratch,
                      expect=(1, 2, 3))
    if "ui-extra" not in denied.stdout + denied.stderr and "full profile" not in denied.stdout + denied.stderr:
        raise RuntimeError("Core UI request did not name the missing profile")
    return "no-UI/down Core clone builds, installs, rebuilds SDK and runs language/UI-denial commands"


def full_install(gate: Gate) -> str:
    root = gate.scratch / "grp-a/auto-man"
    install = gate.scratch / "install-a"
    gate.run("full-install", ["python", "scripts/man-install.py", "install", "--profile", "full",
                              "--install-root", str(install)], root)
    gate.run("full-verify", ["python", "scripts/man-install.py", "verify", "--install-root",
                             str(install), "--profile", "full"], root)
    gate.run("full-metadata", ["cargo", "metadata", "--locked", "--manifest-path",
                               str(install / "sdk/Cargo.toml"), "--no-deps", "--format-version", "1"],
             gate.scratch)
    return "full install verified with locked SDK metadata"


def third_party(gate: Gate) -> str:
    group = gate.scratch / "grp-a"
    project = gate.scratch / "third-party"
    project.mkdir()
    (project / "src").mkdir()
    (project / "Cargo.toml").write_text("""[package]
name = "three-repository-external"
version = "0.1.0"
edition = "2021"

[dependencies]
auto-man-core = { path = "../grp-a/auto-man/crates/auto-man-core" }
auto-host-runtime = { path = "../grp-a/auto-lang/crates/auto-host-runtime" }
auto-tool-protocol = { path = "../grp-a/auto-lang/crates/auto-tool-protocol" }
auto-project-model = { path = "../grp-a/auto-lang/crates/auto-project-model" }
auto-val = { path = "../grp-a/auto-lang/crates/auto-val" }
serde_json = "1"

[workspace]
""", encoding="utf-8")
    source = group / "auto-lang/test/fixtures/modularity/three-repository-consumer/src/lib.rs"
    shutil.copy2(source, project / "src/lib.rs")
    gate.run("third-party-lock", ["cargo", "generate-lockfile"], project, timeout=1800)
    gate.run("third-party-test", ["cargo", "test", "--locked"], project)
    tree = gate.run("third-party-tree", ["cargo", "tree", "--locked", "--edges", "normal,build",
                                         "--prefix", "none"], project).stdout
    lines = {line.removesuffix(" (*)") for line in tree.splitlines() if line.strip()}
    for required in ("auto-man-core", "auto-host-runtime", "auto-tool-protocol", "auto-project-model"):
        if sum(line.split()[0] == required for line in lines) != 1:
            raise RuntimeError(f"third-party source identity invalid: {required}")
    if any(line.startswith(("auto-ui", "auto-lang v", "auto-man v")) for line in lines):
        raise RuntimeError("UI or compatibility implementation in third-party Core closure")
    return "external crate executes management + SDK + protocol with one source"


def installed_blueprints(gate: Gate) -> str:
    install = gate.scratch / "install-a"
    spec = install / "sdk/packages/blueprints/form/login/spec.md"
    original = spec.read_bytes()
    marker = b"PLAN832_INSTALLED_SDK_ONLY"
    try:
        spec.write_bytes(original + b"\n" + marker + b"\n")
        shown = gate.run("installed-blueprints", [str(install / exe("auto")), "bp", "show", "form/login"],
                         gate.scratch)
        if marker.decode() not in shown.stdout:
            raise RuntimeError("installed CLI did not read its own SDK blueprint")
    finally:
        spec.write_bytes(original)
    return "installed CLI reads unique marker from its own SDK, not development sources"


def installed_ui_receipt_controls(gate: Gate, install: Path, fixture: Path) -> str:
    """Freeze the selected UI installation through actual staging and swap."""
    project = gate.scratch / "ui-receipt-project"
    bundle = gate.scratch / "ui-receipt-delivery"
    other = gate.scratch / "ui-receipt-other-install"
    shutil.copytree(fixture, project)
    shutil.copytree(install, other, ignore=shutil.ignore_patterns("target", ".git", "node_modules"))
    # Distinguish the two receipt identities: checksums provide consistency,
    # not a signature; this isolated test changes only the claimed UI SHA.
    other_receipt = other / "install-manifest.json"
    doc = json.loads(other_receipt.read_text(encoding="utf-8"))
    doc["sources"]["auto-ui"] = "0123456789abcdef0123456789abcdef01234567"
    other_receipt.write_text(json.dumps(doc, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    gate.run("ui-receipt-other-verify", [sys.executable, str(MAN / "scripts/man-install.py"),
             "verify", "--profile", "full", "--install-root", str(other)], gate.scratch)
    auto = install / exe("auto")
    command = [str(auto), "gen", "--delivery-root", str(bundle)]
    other_env = {"AUTO_UI_SOURCE_ROOT": str(other / "sdk")}
    gate.run("ui-receipt-other-baseline", command, project, extra=other_env, timeout=600)
    manifest = json.loads((bundle / "delivery-manifest.json").read_text(encoding="utf-8"))
    if (Path(manifest["producer"]["ui_source_root"]).resolve() != (other / "sdk").resolve()
            or manifest["producer"]["ui_git_head"] != doc["sources"]["auto-ui"]):
        raise RuntimeError("independent UI receipt identity was lost or borrowed from producer")
    main = bundle / "app/src/main.rs"
    manifest_path = bundle / "delivery-manifest.json"
    for label, ui_install, extra in (("default", install, None),
                                     ("explicit-same", install, {"AUTO_UI_SOURCE_ROOT": str(install / "sdk")}),
                                     ("explicit-other", other, other_env)):
        source = ui_install / "sdk/crates/auto-ui-compiler/src/ui_gen/vue.rs"
        original = source.read_bytes(); old_main = main.read_bytes()
        sentinel = old_main + b"\n// PLAN842_UI_RECEIPT_SENTINEL\n"; old_manifest = manifest_path.read_bytes()
        log = gate.scratch / "logs" / f"ui-receipt-staged-drift-{label}.log"
        log.parent.mkdir(exist_ok=True)
        proc = None
        try:
            main.write_bytes(sentinel)
            with log.open("w", encoding="utf-8") as output:
                proc = subprocess.Popen(command, cwd=str(project), env=env(extra), stdout=output, stderr=subprocess.STDOUT)
                deadline = time.monotonic() + 120; stage = None
                while time.monotonic() < deadline and proc.poll() is None:
                    stages = list(bundle.parent.glob("." + bundle.name + ".delivery-staging-*"))
                    stage = next((p for p in stages if (p / "crates/auto-ui-compiler").is_dir() and not (p / "crates/auto-ui-compiler/src/ui_gen/vue.rs").exists()), None)
                    if stage is not None: break
                    time.sleep(0.001)
                if stage is None: raise RuntimeError(f"{label}: did not reach UI staging before the file copy")
                source.write_bytes(original + b"\n// PLAN842_UI_STAGED_DRIFT\n")
                copied = stage / "crates/auto-ui-compiler/src/ui_gen/vue.rs"
                while time.monotonic() < deadline and proc.poll() is None and not copied.is_file(): time.sleep(0.001)
                if not copied.is_file(): raise RuntimeError(f"{label}: staged UI file not observed")
                source.write_bytes(original)
                code = proc.wait(timeout=120)
            if code not in (1, 2) or "producer" not in log.read_text(encoding="utf-8", errors="replace").lower():
                raise RuntimeError(f"{label}: copied UI drift accepted, exit={code}")
            if main.read_bytes() != sentinel or manifest_path.read_bytes() != old_manifest:
                raise RuntimeError(f"{label}: copied UI drift changed previous delivery")
        finally:
            if proc is not None and proc.poll() is None: proc.kill(); proc.wait(timeout=10)
            source.write_bytes(original); main.write_bytes(old_main)
    # Keep the changed UI receipt in place until the attempted swap, so the
    # frozen receipt's final unchanged check must fail independently of bytes.
    receipt_before = other_receipt.read_bytes(); old_main = main.read_bytes()
    sentinel = old_main + b"\n// PLAN842_UI_RECEIPT_CHANGE\n"; old_manifest = manifest_path.read_bytes()
    log = gate.scratch / "logs/ui-receipt-changed-during-copy.log"; proc = None
    try:
        main.write_bytes(sentinel)
        with log.open("w", encoding="utf-8") as output:
            proc = subprocess.Popen(command, cwd=str(project), env=env(other_env), stdout=output, stderr=subprocess.STDOUT)
            deadline = time.monotonic() + 120; observed = False
            while time.monotonic() < deadline and proc.poll() is None:
                stages = list(bundle.parent.glob("." + bundle.name + ".delivery-staging-*"))
                if any((p / "crates/auto-ui-compiler/src/ui_gen/vue.rs").is_file() for p in stages):
                    other_receipt.write_bytes(receipt_before + b"\n"); observed = True; break
                time.sleep(0.001)
            if not observed: raise RuntimeError("UI receipt change did not reach staging")
            code = proc.wait(timeout=120)
        if code not in (1, 2) or "producer" not in log.read_text(encoding="utf-8", errors="replace").lower():
            raise RuntimeError(f"UI receipt drift was accepted, exit={code}")
        if main.read_bytes() != sentinel or manifest_path.read_bytes() != old_manifest:
            raise RuntimeError("UI receipt change modified previous delivery")
    finally:
        if proc is not None and proc.poll() is None: proc.kill(); proc.wait(timeout=10)
        other_receipt.write_bytes(receipt_before); main.write_bytes(old_main)
    gate.run("ui-receipt-other-recovery", command, project, extra=other_env, timeout=600)
    gate.run("ui-receipt-other-recovery-verify", [sys.executable, str(bundle / "verify.py")], bundle)
    return "each selected UI receipt binds source identity, staged bytes and swap"


def installed_rust_delivery(gate: Gate, install: Path, fixture: Path) -> str:
    """Exercise installed SDK projection through the real CLI and consumer."""
    project = gate.scratch / "installed-rust-project"
    bundle = gate.scratch / "installed-rust-delivery"
    shutil.copytree(fixture, project)
    auto = install / exe("auto")
    command = [str(auto), "gen", "--delivery-root", str(bundle)]
    gate.run("installed-rust-delivery", command, project, timeout=600)
    manifest = json.loads((bundle / "delivery-manifest.json").read_text(encoding="utf-8"))
    if Path(manifest["producer"]["source_root"]).resolve() != (install / "sdk").resolve():
        raise RuntimeError("installed delivery did not use its adjacent SDK")
    install_manifest = json.loads((install / "install-manifest.json").read_text(encoding="utf-8"))
    if (manifest["producer"]["git_head"] != install_manifest["sources"]["auto-lang"]
            or manifest["producer"]["ui_git_head"] != install_manifest["sources"]["auto-ui"]):
        raise RuntimeError("delivery producer revisions do not match the installed sources")
    dialect_entries = [entry for entry in manifest["crates"] if entry["name"] == "auto-ui-dialect"]
    if len(dialect_entries) != 1 or dialect_entries[0].get("origin_repo") != "auto-ui":
        raise RuntimeError("delivery UI crate owner is missing or incorrect")
    generated = (bundle / "app/src/main.rs").read_text(encoding="utf-8")
    app_manifest = (bundle / "app/Cargo.toml").read_text(encoding="utf-8")
    if "auto_lang::" in generated or 'auto-lang = {' in app_manifest:
        raise RuntimeError("generated Rust app still depends on the old auto-lang facade")
    if "auto_ui_runtime::ui::desktop_protocol" not in generated:
        raise RuntimeError("generated desktop entry does not use the UI runtime owner")
    source = install / "sdk/crates/auto-ui-dialect/src/lib.rs"
    copied = bundle / "crates/auto-ui-dialect/src/lib.rs"
    if source.read_bytes() != copied.read_bytes():
        raise RuntimeError("delivered UI source differs from the installed SDK")
    gate.run("installed-rust-fresh-lock", ["cargo", "generate-lockfile"], bundle, timeout=1800)
    gate.run("installed-rust-locked-build", ["cargo", "build", "--locked"], bundle, timeout=3600)
    # Run the actual generated initializer in a fresh test process. Restore
    # the exact source before checking/reusing the delivery artifact.
    main_path = bundle / "app/src/main.rs"
    main_bytes = main_path.read_bytes()
    probe = r'''
#[cfg(test)]
mod plan842_host_probe {
    use std::sync::Arc;
    use auto_lang_core::vm::host_capabilities::{
        clear_process_default_frame_provider, process_default_frame_provider,
        set_process_default_frame_provider, FrameProvider,
    };
    struct Fake;
    impl FrameProvider for Fake {
        fn begin_ms(&self) -> i64 { 17 }
        fn present_ms(&self) -> i64 { 31 }
    }
    #[test]
    fn plan842_generated_host() {
        clear_process_default_frame_provider();
        assert!(process_default_frame_provider().is_none());
        super::install_generated_ui_host();
        assert!(process_default_frame_provider().is_some(), "UI default missing");
        clear_process_default_frame_provider();
        auto_lang_core::install_ui_host_capabilities();
        assert!(process_default_frame_provider().is_some(), "SDK hook missing");
        set_process_default_frame_provider(Arc::new(Fake));
        super::install_generated_ui_host();
        let current = process_default_frame_provider().unwrap();
        assert_eq!((current.begin_ms(), current.present_ms()), (17, 31));
    }
}
'''
    try:
        main_path.write_bytes(main_bytes + probe.encode("utf-8"))
        host_probe = gate.run("installed-rust-host-probe", ["cargo", "test", "--locked", "--bin",
                 manifest["app"]["package"], "plan842_generated_host", "--", "--test-threads=1"],
                 bundle, timeout=1800)
        if "test plan842_host_probe::plan842_generated_host ... ok" not in host_probe.stdout:
            raise RuntimeError("generated host probe selected no passing test")
    finally:
        main_path.write_bytes(main_bytes)
    if main_path.read_bytes() != main_bytes:
        raise RuntimeError("generated host probe failed to restore the source")
    tree = gate.run("installed-rust-tree", ["cargo", "tree", "--locked", "--edges", "normal,build,dev", "--prefix", "none"], bundle)
    if any(line.startswith("auto-lang v") for line in tree.stdout.splitlines()):
        raise RuntimeError("generated app dependency closure still includes auto-lang")
    gate.run("installed-rust-verify", [sys.executable, str(bundle / "verify.py")], bundle)

    # Corrupt the actual installed input; restore it before checking recovery.
    watched = [bundle / "delivery-manifest.json", bundle / "app/src/main.rs", bundle / "assets/avatar.png"]
    before = {str(path.relative_to(bundle)): sha256(path) for path in watched}
    for key in ("AUTO_DELIVERY_SOURCE_ROOT", "AUTO_UI_SOURCE_ROOT"):
        missing = gate.scratch / "missing-explicit-source"
        failure = gate.run("installed-rust-invalid-" + key.lower(), command, project,
                           extra={key: str(missing)}, timeout=600, expect=(1, 2))
        if key not in (failure.stdout + failure.stderr):
            raise RuntimeError(f"invalid {key} did not receive a named diagnostic")
        if before != {str(path.relative_to(bundle)): sha256(path) for path in watched}:
            raise RuntimeError(f"invalid {key} changed the prior artifact")
    sdk_manifest = install / "sdk/crates/auto-lang/Cargo.toml"
    original = sdk_manifest.read_bytes()
    expected = b'test-cases = ["auto-lang-core/test-cases"]'
    altered = original.replace(expected, b'test-cases = ["plan842-invalid"]')
    if original.count(expected) != 1 or altered == original:
        raise RuntimeError("installed SDK shape or mutation did not match the control")
    try:
        sdk_manifest.write_bytes(altered)
        failure = gate.run("installed-rust-bad-producer", command, project, timeout=600, expect=(1, 2))
        if "producer" not in (failure.stdout + failure.stderr).lower():
            raise RuntimeError("bad producer failed without its named diagnostic")
        after = {str(path.relative_to(bundle)): sha256(path) for path in watched}
        if before != after:
            raise RuntimeError("failed delivery changed the prior artifact")
    finally:
        sdk_manifest.write_bytes(original)
    gate.run("installed-rust-restored-install-verify",
             [sys.executable, str(MAN / "scripts/man-install.py"), "verify",
              "--profile", "full", "--install-root", str(install)], gate.scratch)
    gate.run("installed-rust-recovery", command, project, timeout=600)
    gate.run("installed-rust-recovery-verify", [sys.executable, str(bundle / "verify.py")], bundle)
    # Real developer generation must reject an existing but incomplete UI
    # source before changing an already generated workspace.
    dev_project = gate.scratch / "installed-dev-source-project"
    dev_workspace = gate.scratch / "installed-dev-source-workspace"
    partial_ui = gate.scratch / "installed-partial-ui-source"
    shutil.copytree(fixture, dev_project)
    (partial_ui / "crates/auto-ui-runtime").mkdir(parents=True)
    dev_env = {"AUTO_RUST_WORKSPACE": str(dev_workspace)}
    gate.run("installed-dev-source-baseline", [str(auto), "gen"], dev_project, extra=dev_env)
    workspace_manifest = dev_workspace / "Cargo.toml"
    previous = workspace_manifest.read_bytes()
    failure = gate.run("installed-dev-source-partial", [str(auto), "gen"], dev_project,
                       extra={**dev_env, "AUTO_UI_SOURCE_ROOT": str(partial_ui)}, expect=(1, 2))
    if "AUTO_UI_SOURCE_ROOT" not in failure.stdout + failure.stderr:
        raise RuntimeError("incomplete UI root was not identified")
    if workspace_manifest.read_bytes() != previous:
        raise RuntimeError("incomplete UI root changed the previous workspace")
    for key, source in (("AUTO_LANG_ROOT", install / "sdk"),
                        ("AUTO_LANG_CRATE", install / "sdk/crates/auto-lang")):
        gate.run("installed-dev-valid-" + key.lower(), [str(auto), "gen"], dev_project,
                 extra={**dev_env, key: str(source)})
    previous = workspace_manifest.read_bytes()
    partial_lang = gate.scratch / "installed-partial-language-source"
    (partial_lang / "crates/auto-lang").mkdir(parents=True)
    (partial_lang / "crates/auto-lang/Cargo.toml").write_text("[package", encoding="utf-8")
    for key in ("AUTO_LANG_ROOT", "AUTO_DELIVERY_SOURCE_ROOT"):
        failure = gate.run("installed-dev-partial-" + key.lower(), [str(auto), "gen"], dev_project,
                           extra={**dev_env, key: str(partial_lang)}, expect=(1, 2))
        if key not in failure.stdout + failure.stderr:
            raise RuntimeError(f"incomplete {key} was not identified")
        if workspace_manifest.read_bytes() != previous:
            raise RuntimeError(f"incomplete {key} changed the previous workspace")

    # A developer source whose direct packages exist can still have a missing
    # local dependency; reject it before changing either old output.
    broken_lang = gate.scratch / "installed-dev-broken-transitive-lang"
    (broken_lang / "crates").mkdir(parents=True)
    (broken_lang / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
    for name in ("auto-lang", "auto-host-runtime", "a2r-std", "auto-media-core"):
        package = broken_lang / "crates" / name
        (package / "src").mkdir(parents=True)
        dependency = '\n[dependencies]\nauto-val = { path = "../auto-val" }\n' if name == "auto-lang" else ""
        (package / "Cargo.toml").write_text(f'[package]\nname = "{name}"\nversion = "0.1.0"\n' + dependency, encoding="utf-8")
        (package / "src/lib.rs").write_text("", encoding="utf-8")
    broken_ui = gate.scratch / "installed-dev-broken-transitive-ui"
    package = broken_ui / "crates/auto-ui-runtime"
    (package / "src").mkdir(parents=True)
    (package / "Cargo.toml").write_text('[package]\nname = "auto-ui-runtime"\nversion = "0.2.0"\n[dependencies]\nauto-ui-compiler = { path = "../auto-ui-compiler" }\n', encoding="utf-8")
    (package / "src/lib.rs").write_text("", encoding="utf-8")
    dev_main = dev_workspace / dev_project.name / "src/main.rs"
    dev_main_before = dev_main.read_bytes()
    try:
        dev_main.write_bytes(dev_main_before + b"\n// PLAN842_TRANSITIVE_SENTINEL\n")
        for case, key, source in (("installed-dev-broken-transitive-lang", "AUTO_LANG_ROOT", broken_lang),
                                  ("installed-dev-broken-transitive-ui", "AUTO_UI_SOURCE_ROOT", broken_ui)):
            failure = gate.run(case, [str(auto), "gen"], dev_project,
                               extra={**dev_env, key: str(source)}, expect=(1, 2))
            if key not in failure.stdout + failure.stderr:
                raise RuntimeError(f"{case} lacked named diagnostic")
            if workspace_manifest.read_bytes() != previous or dev_main.read_bytes() != dev_main_before + b"\n// PLAN842_TRANSITIVE_SENTINEL\n":
                raise RuntimeError(f"{case} changed old developer output")
    finally:
        dev_main.write_bytes(dev_main_before)

    # Exercise Cargo graph semantics through both real generation entry points.
    # This is an ordinary developer source, intentionally detached from a receipt.
    graph_sdk = gate.scratch / "installed-dev-cargo-graph-sdk"
    shutil.copytree(install / "sdk", graph_sdk, ignore=shutil.ignore_patterns("target", ".git", "node_modules"))
    graph_env = {"AUTO_LANG_ROOT": str(graph_sdk), "AUTO_UI_SOURCE_ROOT": str(graph_sdk)}
    graph_bundle = gate.scratch / "installed-dev-cargo-graph-delivery"
    graph_command = [str(auto), "gen", "--delivery-root", str(graph_bundle)]
    graph_delivery_env = {"AUTO_DELIVERY_SOURCE_ROOT": str(graph_sdk), "AUTO_UI_SOURCE_ROOT": str(graph_sdk)}
    gate.run("installed-dev-graph-baseline", [str(auto), "gen"], dev_project, extra={**dev_env, **graph_env})
    gate.run("installed-dev-graph-delivery-baseline", graph_command, dev_project, extra=graph_delivery_env)
    graph_main = graph_bundle / "app/src/main.rs"
    graph_manifest = graph_bundle / "delivery-manifest.json"
    ast_manifest = graph_sdk / "crates/auto-ace-config/Cargo.toml"
    ui_manifest = graph_sdk / "crates/auto-ui-runtime/Cargo.toml"
    val_manifest = graph_sdk / "crates/auto-val/Cargo.toml"
    ast_original = ast_manifest.read_text(encoding="utf-8")
    ui_original = ui_manifest.read_text(encoding="utf-8")
    val_original = val_manifest.read_text(encoding="utf-8")
    if val_original.count('version = "0.1.0"') != 1:
        raise RuntimeError("Cargo graph value package version fixture changed")
    original_edge = 'auto-val = { path = "../auto-val", features = ["serde"] }'
    if ast_original.count(original_edge) != 1:
        raise RuntimeError("Cargo graph fixture does not match expected dependency")
    ui_edge = 'auto-ui-compiler = { path = "../auto-ui-compiler"'
    if ui_original.count(ui_edge) != 1:
        raise RuntimeError("Cargo graph UI fixture does not match expected dependency")
    bad_cases = {
        "normal-cycle": (ast_manifest, ast_original.replace("[dependencies]", '[dependencies]\nauto-host-runtime = { path = "../auto-host-runtime" }', 1)),
        "wrong-package": (ast_manifest, ast_original.replace(original_edge, original_edge.replace("../auto-val", "../auto-atom"))),
        "wrong-version": (ast_manifest, ast_original.replace(original_edge, original_edge.replace('path = "../auto-val"', 'path = "../auto-val", version = "=9.9.9"'))),
        "ui-wrong-package": (ui_manifest, ui_original.replace(ui_edge, ui_edge.replace("../auto-ui-compiler", "../auto-ace-config"))),
        "invalid-path-only-package-version": (val_manifest, val_original.replace('version = "0.1.0"', 'version = "bogus"', 1)),
    }
    workspace_main = dev_workspace / dev_project.name / "src/main.rs"
    try:
        for case, (path, content) in bad_cases.items():
            path.write_text(content, encoding="utf-8")
            for suffix, command_line, extra, output_main, output_manifest in (
                    ("workspace", [str(auto), "gen"], {**dev_env, **graph_env}, workspace_main, workspace_manifest),
                    ("delivery", graph_command, graph_delivery_env, graph_main, graph_manifest)):
                old_main = output_main.read_bytes()
                sentinel = old_main + b"\n// PLAN842_CARGO_GRAPH_SENTINEL\n"
                old_manifest = output_manifest.read_bytes()
                try:
                    output_main.write_bytes(sentinel)
                    failure = gate.run("installed-dev-graph-" + case + "-" + suffix, command_line,
                                       dev_project, extra=extra, expect=(1, 2), timeout=600)
                    if "producer" not in (failure.stdout + failure.stderr).lower():
                        raise RuntimeError(f"{case} {suffix} lacked producer diagnostic")
                    if output_main.read_bytes() != sentinel or output_manifest.read_bytes() != old_manifest:
                        raise RuntimeError(f"{case} {suffix} changed old output")
                finally:
                    output_main.write_bytes(old_main)
            path.write_text({ast_manifest: ast_original, ui_manifest: ui_original, val_manifest: val_original}[path], encoding="utf-8")
        # Both a renamed dependency and a cycle containing a dev edge are legal.
        ast_manifest.write_text(ast_original.replace(original_edge, 'auto_val = { package = "auto-val", path = "../auto-val", features = ["serde"] }') + '\n[dev-dependencies]\nauto-host-runtime = { path = "../auto-host-runtime" }\n', encoding="utf-8")
        gate.run("installed-dev-graph-legal-workspace", [str(auto), "gen"], dev_project, extra={**dev_env, **graph_env})
        gate.run("installed-dev-graph-legal-delivery", graph_command, dev_project, extra=graph_delivery_env)
        gate.run("installed-dev-graph-legal-cargo", ["cargo", "metadata", "--offline", "--format-version", "1"], dev_workspace, timeout=1800)
    finally:
        ast_manifest.write_text(ast_original, encoding="utf-8")
        ui_manifest.write_text(ui_original, encoding="utf-8")
        val_manifest.write_text(val_original, encoding="utf-8")
    gate.run("installed-dev-graph-recovery", [str(auto), "gen"], dev_project, extra=dev_env)

    # Windows permits alternative spellings of the same installed SDK. They
    # must use the frozen receipt through every explicit source entry point.
    if os.name == "nt":
        sdk_alias = install / "SDK"
        if not os.path.samefile(sdk_alias, install / "sdk"):
            raise RuntimeError("SDK alias fixture is not the same filesystem directory")
        alias_env = {"AUTO_LANG_ROOT": str(sdk_alias), "AUTO_UI_SOURCE_ROOT": str(sdk_alias)}
        gate.run("installed-sdk-alias-valid-workspace", [str(auto), "gen"], dev_project, extra={**dev_env, **alias_env})
        gate.run("installed-sdk-alias-valid-delivery", command, project,
                 extra={"AUTO_DELIVERY_SOURCE_ROOT": str(sdk_alias), "AUTO_UI_SOURCE_ROOT": str(sdk_alias)}, timeout=600)
        alias_doc = json.loads((bundle / "delivery-manifest.json").read_text(encoding="utf-8"))
        if (alias_doc["producer"]["git_head"] != install_manifest["sources"]["auto-lang"] or
                alias_doc["producer"]["ui_git_head"] != install_manifest["sources"]["auto-ui"]):
            raise RuntimeError("aliased installed source lost its receipt identity")
        dev_main = dev_workspace / dev_project.name / "src/main.rs"
        old_dev = dev_main.read_bytes(); dev_sentinel = old_dev + b"\n// PLAN842_SDK_ALIAS_SENTINEL\n"
        old_bundle = (bundle / "app/src/main.rs").read_bytes(); bundle_sentinel = old_bundle + b"\n// PLAN842_SDK_ALIAS_SENTINEL\n"
        old_workspace_manifest = workspace_manifest.read_bytes()
        old_bundle_manifest = (bundle / "delivery-manifest.json").read_bytes()
        altered_source = install / "sdk/crates/auto-ace-config/src/lib.rs"
        old_source = altered_source.read_bytes()
        try:
            dev_main.write_bytes(dev_sentinel); (bundle / "app/src/main.rs").write_bytes(bundle_sentinel)
            altered_source.write_bytes(old_source + b"\n// PLAN842_SDK_ALIAS_TAMPER\n")
            for case, cmd, cwd, extra in (
                    ("lang-root", [str(auto), "gen"], dev_project, {**dev_env, "AUTO_LANG_ROOT": str(sdk_alias), "AUTO_UI_SOURCE_ROOT": str(UI)}),
                    ("lang-crate", [str(auto), "gen"], dev_project, {**dev_env, "AUTO_LANG_CRATE": str(sdk_alias / "crates/auto-lang"), "AUTO_UI_SOURCE_ROOT": str(UI)}),
                    ("ui-root", [str(auto), "gen"], dev_project, {**dev_env, "AUTO_LANG_ROOT": str(graph_sdk), "AUTO_UI_SOURCE_ROOT": str(sdk_alias)}),
                    ("delivery-root", command, project, {"AUTO_DELIVERY_SOURCE_ROOT": str(sdk_alias), "AUTO_UI_SOURCE_ROOT": str(UI)}),
                    ("delivery-ui-root", command, project, {"AUTO_DELIVERY_SOURCE_ROOT": str(graph_sdk), "AUTO_UI_SOURCE_ROOT": str(sdk_alias)})):
                failure = gate.run("installed-sdk-alias-tampered-" + case, cmd, cwd, extra=extra, expect=(1, 2), timeout=600)
                if "producer" not in (failure.stdout + failure.stderr).lower():
                    raise RuntimeError(f"SDK alias {case} lacked producer diagnostic")
                if (dev_main.read_bytes() != dev_sentinel or workspace_manifest.read_bytes() != old_workspace_manifest
                        or (bundle / "app/src/main.rs").read_bytes() != bundle_sentinel
                        or (bundle / "delivery-manifest.json").read_bytes() != old_bundle_manifest):
                    raise RuntimeError(f"SDK alias {case} changed old output")
        finally:
            altered_source.write_bytes(old_source); dev_main.write_bytes(old_dev); (bundle / "app/src/main.rs").write_bytes(old_bundle)
        gate.run("installed-sdk-alias-recovered", [str(auto), "gen"], dev_project, extra=dev_env)
        previous = workspace_manifest.read_bytes()

    # Installed SDK discovery must reject a damaged or missing language source
    # without borrowing a sibling or the executable's build-time checkout.
    dev_main = dev_workspace / dev_project.name / "src/main.rs"
    dev_main_before = dev_main.read_bytes()
    dev_sentinel = dev_main_before + b"\n// PLAN842_R2_DEV_SENTINEL\n"
    bundle_main = bundle / "app/src/main.rs"
    bundle_main_before = bundle_main.read_bytes()
    bundle_sentinel = bundle_main_before + b"\n// PLAN842_R2_DELIVERY_SENTINEL\n"
    bundle_manifest_before = (bundle / "delivery-manifest.json").read_bytes()
    lang_package = install / "sdk/crates/auto-lang"
    held_lang = gate.scratch / "held-installed-auto-lang"
    source_manifest = lang_package / "Cargo.toml"
    source_before = source_manifest.read_bytes()
    try:
        dev_main.write_bytes(dev_sentinel)
        bundle_main.write_bytes(bundle_sentinel)
        source_manifest.write_text("[package", encoding="utf-8")
        malformed = gate.run("installed-dev-malformed-sdk", [str(auto), "gen"], dev_project,
                             extra=dev_env, expect=(1, 2))
        if "producer" not in (malformed.stdout + malformed.stderr).lower():
            raise RuntimeError("malformed installed SDK lacked producer diagnostic")
        if dev_main.read_bytes() != dev_sentinel or workspace_manifest.read_bytes() != previous:
            raise RuntimeError("malformed installed SDK changed old developer output")
        source_manifest.write_bytes(source_before)
        # A parseable manifest with changed bytes is still inconsistent with
        # the installed receipt and must be rejected before writing output.
        source_manifest.write_bytes(source_before + b"\n# tampered\n")
        tampered = gate.run("installed-dev-tampered-sdk", [str(auto), "gen"], dev_project,
                            extra=dev_env, expect=(1, 2))
        if "producer" not in (tampered.stdout + tampered.stderr).lower():
            raise RuntimeError("tampered installed SDK lacked producer diagnostic")
        if dev_main.read_bytes() != dev_sentinel or workspace_manifest.read_bytes() != previous:
            raise RuntimeError("tampered installed SDK changed old developer output")
        tampered_delivery = gate.run("installed-delivery-tampered-explicit-sdk", command, project,
                                    extra={"AUTO_DELIVERY_SOURCE_ROOT": str(install / "sdk")}, expect=(1, 2))
        if "producer" not in (tampered_delivery.stdout + tampered_delivery.stderr).lower():
            raise RuntimeError("tampered explicit SDK lacked producer diagnostic")
        if bundle_main.read_bytes() != bundle_sentinel or (bundle / "delivery-manifest.json").read_bytes() != bundle_manifest_before:
            raise RuntimeError("tampered explicit SDK changed old delivery")
        source_manifest.write_bytes(source_before)
        lang_package.rename(held_lang)
        for case, cmd, cwd, extra in (
                ("installed-dev-missing-sdk", [str(auto), "gen"], dev_project, dev_env),
                ("installed-delivery-missing-sdk", command, project, None)):
            failure = gate.run(case, cmd, cwd, extra=extra, expect=(1, 2))
            if "producer" not in (failure.stdout + failure.stderr).lower():
                raise RuntimeError(f"{case} lacked producer diagnostic")
        if (dev_main.read_bytes() != dev_sentinel or workspace_manifest.read_bytes() != previous
                or bundle_main.read_bytes() != bundle_sentinel
                or (bundle / "delivery-manifest.json").read_bytes() != bundle_manifest_before):
            raise RuntimeError("missing installed SDK changed old output")
    finally:
        if held_lang.exists():
            held_lang.rename(lang_package)
        source_manifest.write_bytes(source_before)
        dev_main.write_bytes(dev_main_before)
        bundle_main.write_bytes(bundle_main_before)
    # Explicitly selecting the adjacent SDK must not reclassify an installation
    # with a missing receipt as a free-standing development checkout.
    install_receipt = install / "install-manifest.json"
    held_receipt = gate.scratch / "held-install-manifest.json"
    try:
        dev_main.write_bytes(dev_sentinel)
        bundle_main.write_bytes(bundle_sentinel)
        install_receipt.rename(held_receipt)
        for case, cmd, cwd, extra in (
                ("installed-dev-no-receipt-root", [str(auto), "gen"], dev_project,
                 {**dev_env, "AUTO_LANG_ROOT": str(install / "sdk"), "AUTO_UI_SOURCE_ROOT": str(UI)}),
                ("installed-dev-no-receipt-crate", [str(auto), "gen"], dev_project,
                 {**dev_env, "AUTO_LANG_CRATE": str(install / "sdk/crates/auto-lang"), "AUTO_UI_SOURCE_ROOT": str(UI)}),
                ("installed-delivery-no-receipt-root", command, project,
                 {"AUTO_DELIVERY_SOURCE_ROOT": str(install / "sdk"), "AUTO_UI_SOURCE_ROOT": str(UI)}),
                ("installed-dev-no-receipt-alias", [str(auto), "gen"], dev_project,
                 {**dev_env, "AUTO_LANG_ROOT": str(install / ("SDK" if os.name == "nt" else "sdk")), "AUTO_UI_SOURCE_ROOT": str(UI)}),
                ("installed-delivery-no-receipt-alias", command, project,
                 {"AUTO_DELIVERY_SOURCE_ROOT": str(install / ("SDK" if os.name == "nt" else "sdk")), "AUTO_UI_SOURCE_ROOT": str(UI)})):
            failure = gate.run(case, cmd, cwd, extra=extra, expect=(1, 2))
            if "producer" not in (failure.stdout + failure.stderr).lower():
                raise RuntimeError(f"{case} lacked producer diagnostic")
        if (dev_main.read_bytes() != dev_sentinel or workspace_manifest.read_bytes() != previous
                or bundle_main.read_bytes() != bundle_sentinel
                or (bundle / "delivery-manifest.json").read_bytes() != bundle_manifest_before):
            raise RuntimeError("missing receipt changed old output")
    finally:
        if held_receipt.exists(): held_receipt.rename(install_receipt)
        dev_main.write_bytes(dev_main_before)
        bundle_main.write_bytes(bundle_main_before)

    # A different Full installation selected explicitly also remains managed
    # when its receipt is missing, while a standalone source remains valid.
    detached = gate.scratch / "detached-full-no-receipt"
    detached_sdk = detached / "sdk"
    detached_sdk.mkdir(parents=True)
    (detached / exe("auto")).write_bytes(b"")
    (detached / exe("auto-ui-tool")).write_bytes(b"")
    (detached_sdk / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
    for name in ("auto-lang", "auto-host-runtime", "a2r-std", "auto-media-core"):
        package = detached_sdk / "crates" / name
        (package / "src").mkdir(parents=True)
        (package / "Cargo.toml").write_text(f'[package]\nname = "{name}"\nversion = "0.1.0"\n', encoding="utf-8")
        (package / "src/lib.rs").write_text("", encoding="utf-8")
    try:
        dev_main.write_bytes(dev_sentinel)
        bundle_main.write_bytes(bundle_sentinel)
        for case, cmd, cwd, extra in (
                ("installed-dev-detached-no-receipt", [str(auto), "gen"], dev_project,
                 {**dev_env, "AUTO_LANG_ROOT": str(detached_sdk), "AUTO_UI_SOURCE_ROOT": str(UI)}),
                ("installed-delivery-detached-no-receipt", command, project,
                 {"AUTO_DELIVERY_SOURCE_ROOT": str(detached_sdk), "AUTO_UI_SOURCE_ROOT": str(UI)})):
            failure = gate.run(case, cmd, cwd, extra=extra, expect=(1, 2))
            if "producer" not in (failure.stdout + failure.stderr).lower():
                raise RuntimeError(f"{case} lacked producer diagnostic")
        if (dev_main.read_bytes() != dev_sentinel or workspace_manifest.read_bytes() != previous
                or bundle_main.read_bytes() != bundle_sentinel
                or (bundle / "delivery-manifest.json").read_bytes() != bundle_manifest_before):
            raise RuntimeError("detached missing receipt changed old output")
    finally:
        dev_main.write_bytes(dev_main_before)
        bundle_main.write_bytes(bundle_main_before)

    # Cover every producer input class and set difference against the receipt,
    # not just the four packages directly named by the generated workspace.
    dev_main.write_bytes(dev_sentinel)
    bundle_main.write_bytes(bundle_sentinel)
    mutation_cases = (
        ("language-crate", "sdk/crates/auto-ace-config/src/lib.rs", "changed", False),
        ("extra-file", "sdk/crates/auto-ace-config/src/plan842-unlisted.rs", "extra", False),
        ("missing-file", "sdk/crates/auto-ace-config/src/config.rs", "missing", False),
        ("root-input", "sdk/stdlib/auto/image.at", "changed", False),
        ("root-lock", "sdk/Cargo.lock", "changed", False),
        ("patch-source", "sdk/crates/patches/iced_widget/src/lib.rs", "changed", False),
        ("dev-transitive", "sdk/crates/auto-val/src/lib.rs", "changed", True),
    )
    try:
        for label, rel, mutation, dev in mutation_cases:
            path = install / rel
            held = gate.scratch / ("held-" + label)
            original = path.read_bytes() if mutation != "extra" else None
            if mutation == "extra":
                if path.exists(): raise RuntimeError("extra-file control already exists")
                path.write_bytes(b"unregistered")
            elif mutation == "missing":
                path.rename(held)
            else:
                path.write_bytes(original + b"\n# PLAN842_R3_TAMPER\n")
            try:
                failure = gate.run("installed-closure-" + label,
                                   [str(auto), "gen"] if dev else command,
                                   dev_project if dev else project,
                                   extra=dev_env if dev else None, expect=(1, 2), timeout=600)
                if "producer" not in (failure.stdout + failure.stderr).lower():
                    raise RuntimeError(f"{label} lacked producer diagnostic")
                if (dev_main.read_bytes() != dev_sentinel or workspace_manifest.read_bytes() != previous
                        or bundle_main.read_bytes() != bundle_sentinel
                        or (bundle / "delivery-manifest.json").read_bytes() != bundle_manifest_before):
                    raise RuntimeError(f"{label} changed previous output")
            finally:
                if mutation == "extra": path.unlink()
                elif mutation == "missing": held.rename(path)
                else: path.write_bytes(original)

        # Mutate a late copied package only after the staging transaction has
        # begun. Its actual copied bytes must be checked before projection.
        drift_source = install / "sdk/crates/auto-project-model/src/lib.rs"
        drift_original = drift_source.read_bytes()
        drift_log = gate.scratch / "logs/installed-closure-staged-drift.log"
        process = None
        try:
            with drift_log.open("w", encoding="utf-8") as output:
                process = subprocess.Popen(command, cwd=str(project), env=env(), stdout=output,
                                           stderr=subprocess.STDOUT, text=True)
                deadline = time.monotonic() + 120
                observed = False
                while time.monotonic() < deadline and process.poll() is None:
                    stages = list(bundle.parent.glob("." + bundle.name + ".delivery-staging-*"))
                    if any((stage / "crates/auto-lang").is_dir()
                           and not (stage / "crates/auto-project-model").exists() for stage in stages):
                        drift_source.write_bytes(drift_original + b"\n// PLAN842_STAGED_DRIFT\n")
                        observed = True
                        break
                    time.sleep(0.005)
                code = process.wait(timeout=120)
            if not observed: raise RuntimeError("staging drift control did not reach its injection point")
            if code not in (1, 2) or "producer" not in drift_log.read_text(encoding="utf-8").lower():
                raise RuntimeError(f"staged source drift was not rejected: exit={code}")
            if bundle_main.read_bytes() != bundle_sentinel or (bundle / "delivery-manifest.json").read_bytes() != bundle_manifest_before:
                raise RuntimeError("staged source drift changed previous delivery")
        finally:
            if process is not None and process.poll() is None:
                process.kill()
                process.wait(timeout=10)
            drift_source.write_bytes(drift_original)
    finally:
        dev_main.write_bytes(dev_main_before)
        bundle_main.write_bytes(bundle_main_before)

    gate.run("installed-dev-sdk-recovered", [str(auto), "gen"], dev_project, extra=dev_env)
    gate.run("installed-delivery-sdk-recovered", command, project, timeout=600)
    gate.run("installed-delivery-sdk-recovered-verify", [sys.executable, str(bundle / "verify.py")], bundle)
    gate.run("installed-sdk-recovered-install-verify", [sys.executable, str(MAN / "scripts/man-install.py"),
             "verify", "--profile", "full", "--install-root", str(install)], gate.scratch)

    # A manifest alone cannot prove that a replacement is intact. A failed
    # retry must retain the complete transaction backup until a successful swap.
    recovery_project = gate.scratch / "installed-recovery-project"
    recovery_root = gate.scratch / "installed-recovery-delivery"
    backup = gate.scratch / ".installed-recovery-delivery.delivery-old-999999-1"
    shutil.copytree(fixture, recovery_project)
    shutil.copytree(bundle, recovery_root)
    shutil.copytree(bundle, backup)
    (backup / ".delivery-swap.marker").write_text("pid=999999\n", encoding="utf-8")
    backup_manifest = (backup / "delivery-manifest.json").read_bytes()
    backup_app = (backup / "app/Cargo.toml").read_bytes()
    (recovery_root / "app/Cargo.toml").write_bytes(b"corrupt replacement")
    pac = recovery_project / "pac.at"
    pac_bytes = pac.read_bytes()
    pac.write_bytes(pac_bytes + b'\nrust_sidecar {\n    modules: ["glue:missing.rs"]\n}\n')
    recovery_command = [str(auto), "gen", "--delivery-root", str(recovery_root)]
    gate.run("installed-recovery-failed-retry", recovery_command, recovery_project, expect=(1, 2))
    if ((backup / "delivery-manifest.json").read_bytes() != backup_manifest
            or (backup / "app/Cargo.toml").read_bytes() != backup_app
            or (recovery_root / "app/Cargo.toml").read_bytes() != b"corrupt replacement"):
        raise RuntimeError("failed retry did not preserve the recovery backup and root")
    pac.write_bytes(pac_bytes)
    gate.run("installed-recovery-successful-retry", recovery_command, recovery_project)
    gate.run("installed-recovery-successful-verify", [sys.executable, str(recovery_root / "verify.py")], recovery_root)
    if backup.exists():
        raise RuntimeError("successful retry did not collect the replaced transaction backup")
    ui_receipt_detail = installed_ui_receipt_controls(gate, install, fixture)
    return "installed Rust delivery, locked build, source rejection and recovery passed; " + ui_receipt_detail


def installed_ui(gate: Gate) -> str:
    blueprint_detail = installed_blueprints(gate)
    install = gate.scratch / "install-a"
    project = gate.scratch / "ui-project"
    shutil.copytree(gate.scratch / "grp-a/auto-lang/examples/ui/001-helloworld", project)
    auto = install / exe("auto")
    gate.run("installed-gen", [str(auto), "gen"], project, timeout=300)
    gate.run("installed-build", [str(auto), "build"], project, timeout=600)
    if not (project / "gen/front/vue/dist/index.html").is_file():
        raise RuntimeError("installed Vue dist missing")
    rust_detail = installed_rust_delivery(
        gate, install, gate.scratch / "grp-a/auto-lang/test/fixtures/modularity/generated-ui-consumer/proj"
    )
    return f"installed full CLI generates and builds real Vue app; {blueprint_detail}; {rust_detail}"


def relocate_core(gate: Gate) -> str:
    source = gate.scratch / "grp-core"
    for pattern in ("*/target", "*/core/target"):
        for target in source.glob(pattern):
            shutil.rmtree(target)
    shutil.rmtree(gate.scratch / "install-core/sdk/target", ignore_errors=True)
    moved = gate.scratch / "grp-core-b"
    shutil.move(str(source), moved)
    gate.run("relocate-core-independent", ["cargo", "build", "--locked", "--manifest-path", "core/Cargo.toml",
                                           "-p", "auto", "--no-default-features", "--features", "core"],
             moved / "auto-man")
    install = gate.scratch / "install-core-b"
    shutil.move(str(gate.scratch / "install-core"), install)
    gate.run("relocate-core-verify", ["python", "scripts/man-install.py", "verify", "--install-root",
                                      str(install), "--profile", "core"], moved / "auto-man")
    gate.run("relocate-core-metadata", ["cargo", "metadata", "--locked", "--manifest-path",
                                        str(install / "sdk/Cargo.toml"), "--no-deps", "--format-version", "1"],
             gate.scratch)
    result = gate.run("relocate-core-script", [str(install / exe("auto")),
                                                str(gate.scratch / "core-probe.at")], gate.scratch)
    if "core-independent-ok" not in result.stdout:
        raise RuntimeError("relocated Core install failed to execute language script")
    return "Core source and install relocate after deleting every original target"


def relocate(gate: Gate) -> str:
    core_detail = relocate_core(gate)
    source = gate.scratch / "grp-a"
    for target in source.glob("*/target"):
        shutil.rmtree(target)
    moved = gate.scratch / "grp-b"
    shutil.move(str(source), moved)
    gate.run("relocate-core", ["cargo", "build", "--locked", "--manifest-path", "core/Cargo.toml",
                              "-p", "auto", "--no-default-features", "--features", "core"], moved / "auto-man")
    install_b = gate.scratch / "install-b"
    shutil.move(str(gate.scratch / "install-a"), install_b)
    gate.run("relocate-verify", ["python", "scripts/man-install.py", "verify",
                                 "--install-root", str(install_b), "--profile", "full"],
             moved / "auto-man")
    probe = gate.scratch / "relocate-probe.at"
    probe.write_text('fn main() {\n    print("relocated")\n}\n', encoding="utf-8")
    result = gate.run("relocate-script", [str(install_b / exe("auto")), str(probe)], gate.scratch)
    if "relocated" not in result.stdout:
        raise RuntimeError("relocated installed auto failed to execute script")
    gate.run("relocate-metadata", ["cargo", "metadata", "--locked", "--manifest-path",
                                   str(install_b / "sdk/Cargo.toml"), "--no-deps", "--format-version", "1"],
             gate.scratch)
    return "source group and installation relocate without original target/source fallback"


def upgrade_backup(gate: Gate) -> str:
    root = gate.scratch / "grp-b/auto-man"
    install = gate.scratch / "install-b"
    gate.run("upgrade", ["python", "scripts/man-install.py", "install", "--profile", "full",
                         "--install-root", str(install)], root)
    backups = list(gate.scratch.glob(".install-b.man-backup-*"))
    if not backups:
        raise RuntimeError("managed previous-install backup missing")
    return f"upgrade verified; previous install preserved at {backups[-1].name}"


def unmanaged(gate: Gate) -> str:
    root = gate.scratch / "unmanaged"
    root.mkdir()
    marker = root / "user-data.txt"
    marker.write_text("keep me", encoding="utf-8")
    gate.run("unmanaged-reject", ["python", "scripts/man-install.py", "install", "--profile", "core",
                                  "--install-root", str(root), "--skip-build"],
             gate.scratch / "grp-b/auto-man", expect=(2,))
    if marker.read_text(encoding="utf-8") != "keep me":
        raise RuntimeError("unmanaged user file changed")
    return "unknown non-empty directory rejected; user bytes preserved"


def failure(gate: Gate, point: str) -> str:
    install = gate.scratch / "install-b"
    before = sha256(install / "install-manifest.json")
    gate.run(f"failure-{point}", ["python", "scripts/man-install.py", "install", "--profile", "full",
                                  "--install-root", str(install), "--skip-build", "--fail-point", point],
             gate.scratch / "grp-b/auto-man", expect=(2,))
    if sha256(install / "install-manifest.json") != before:
        raise RuntimeError(f"{point} changed the previous verified install")
    leftovers = list(gate.scratch.glob(".install-b.man-staging-*"))
    if leftovers:
        raise RuntimeError(f"owned staging left after {point}: {leftovers}")
    gate.run(f"failure-{point}-verify", ["python", "scripts/man-install.py", "verify",
                                         "--install-root", str(install), "--profile", "full"],
             gate.scratch / "grp-b/auto-man")
    return f"{point} failure is named and previous install remains intact"


def tamper(gate: Gate) -> str:
    install = gate.scratch / "install-b"
    target = install / "sdk/crates/auto-tool-protocol/src/version.rs"
    original = target.read_bytes()
    mutated = bytearray(original)
    mutated[0] ^= 1
    try:
        target.write_bytes(mutated)
        gate.run("tamper-verify", ["python", "scripts/man-install.py", "verify",
                                   "--install-root", str(install), "--profile", "full"],
                 gate.scratch / "grp-b/auto-man", expect=(2,))
    finally:
        target.write_bytes(original)
    gate.run("tamper-restore", ["python", "scripts/man-install.py", "verify",
                                "--install-root", str(install), "--profile", "full"],
             gate.scratch / "grp-b/auto-man")
    return "equal-length content tamper rejected; restored bytes verify green"


def missing_tool(gate: Gate) -> str:
    project = gate.scratch / "negative-ui-project"
    shutil.copytree(gate.scratch / "grp-b/auto-lang/examples/ui/001-helloworld", project)
    missing = gate.scratch / "missing-auto-ui-tool.exe"
    gate.run("missing-tool", [str(gate.scratch / "install-b" / exe("auto")), "gen"], project,
             {"AUTO_UI_TOOL_BIN": str(missing)}, expect=(1, 2))
    if (project / "gen").exists():
        raise RuntimeError("missing tool produced generation side effects")
    return "missing explicit tool rejected before generation side effects"


def owner_liveness(gate: Gate) -> str:
    import contextlib
    import importlib.util
    import io

    spec = importlib.util.spec_from_file_location("man_install_liveness", MAN / "scripts/man-install.py")
    installer = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(installer)

    def staging(label: str, pid: int) -> tuple[Path, Path]:
        root = gate.scratch / f"owner-{label}"
        stage = root.with_name(f".{root.name}.man-staging-{label}")
        stage.mkdir()
        (stage / ".man-staging.marker").write_text(json.dumps({"schema": "man-staging/1", "pid": pid}))
        (stage / "user-input.txt").write_text("preserve unless owner is confirmed dead")
        return root, stage

    if os.name == "nt":
        root, protected = staging("protected", 4)
        if installer.process_alive(4) is False:
            raise RuntimeError("protected System process must not be classified as dead")
        installer.recover_stale_staging(root)
        if not protected.exists():
            raise RuntimeError("unqueryable protected owner staging was deleted")
        shutil.rmtree(protected)
    root, live = staging("live", os.getpid())
    installer.recover_stale_staging(root)
    if not live.exists():
        raise RuntimeError("live owner staging was deleted")
    shutil.rmtree(live)
    root, dead = staging("dead", 2147483647)
    installer.recover_stale_staging(root)
    if dead.exists():
        raise RuntimeError("confirmed-dead owner staging was not reclaimed")
    root, unknown = staging("unknown", 12345)
    original = installer.process_alive
    diagnostics = io.StringIO()
    try:
        installer.process_alive = lambda _pid: None
        with contextlib.redirect_stderr(diagnostics):
            installer.recover_stale_staging(root)
    finally:
        installer.process_alive = original
    if not unknown.exists() or "owner liveness unknown" not in diagnostics.getvalue():
        raise RuntimeError("unknown owner must be preserved and named")
    shutil.rmtree(unknown)
    return "protected/unknown/live staging preserved; confirmed-dead staging reclaimed"


def documented_restore(gate: Gate) -> str:
    root = gate.scratch / "install-b"
    source = gate.scratch / "grp-b/auto-man"
    upgraded = gate.run("documented-restore-upgrade",
                        ["python", "scripts/man-install.py", "install", "--profile", "full",
                         "--install-root", str(root), "--skip-build"], source)
    backup = Path(json.loads(upgraded.stdout)["backup_root"])
    failed = root.with_name(f"{root.name}.man-failed-{os.getpid()}")
    os.replace(root, failed)
    os.replace(backup, root)
    marker = root / ".man-backup.marker"
    if not marker.is_file():
        raise RuntimeError("real upgrade backup lacks its transaction marker")
    os.replace(marker, gate.scratch / "restored-backup-marker.txt")
    gate.run("documented-restore-verify", ["python", "scripts/man-install.py", "verify",
                                           "--install-root", str(root), "--profile", "full"], source)
    result = gate.run("documented-restore-command", [str(root / exe("auto")),
                                                      str(gate.scratch / "relocate-probe.at")],
                      gate.scratch)
    if "relocated" not in result.stdout:
        raise RuntimeError("restored backup failed to execute the previous language command")
    return "real backup follows documented marker preservation, verifies and runs"


def recovery(gate: Gate) -> str:
    gate.run("recovery-install", ["python", "scripts/man-install.py", "install", "--profile", "full",
                                  "--install-root", str(gate.scratch / "install-b"), "--skip-build"],
             gate.scratch / "grp-b/auto-man")
    detail = owner_liveness(gate)
    restored = documented_restore(gate)
    return f"post-failure managed install verifies green; {detail}; {restored}"


if __name__ == "__main__":
    sys.exit(main())
