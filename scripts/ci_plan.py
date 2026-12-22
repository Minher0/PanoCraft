#!/usr/bin/env python3
"""Which jobs of build.yml have something new to check.

A job runs again only if a file it depends on, or its own description in
build.yml, changed since it last succeeded on an ancestor of this commit. What
it made then is reused. So the commit tested on a branch is published from main
at once, and a change of the interface does not wait for the engine.

    ci_plan.py          prints the plan; writes `run` and `from` to GITHUB_OUTPUT
    ci_plan.py --test   checks the rules themselves

`run`: {job: true or false}; `from`: {job: number of the run that has its files}.
A commit message with [essai] only builds what can be tried (never on main).
"""
import fnmatch
import json
import os
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor

import yaml

FLOW = ".github/workflows/build.yml"
CORE = ["Cargo.toml", "Cargo.lock", "crates/panocore/*"]
CLI = CORE + ["crates/panocraft-cli/*", "scripts/make_test_data.py"]
SHELL = CORE + ["ui/*", "src-tauri/*"]
PHONE_ONLY = ["src-tauri/gen/android/*", "src-tauri/src/android.rs", "src-tauri/tauri.android.conf.json"]
WINDOWS_ONLY = ["src-tauri/windows/*", "src-tauri/tauri.windows.conf.json"]
# job: (depends on, except, artifact others need from it)
JOBS = {
    "ui": (["ui/*", "CHANGELOG.md", "scripts/release_notes.py", "src-tauri/tauri.conf.json"], [], None),
    "core": (CLI + ["scripts/check_sphere.py"], [], None),
    "irregular": (CLI + ["scripts/check_video_coverage.py"], [], None),
    "app-e2e": (SHELL + ["scripts/make_test_data.py", "scripts/e2e_app.py"], PHONE_ONLY + WINDOWS_ONLY, None),
    "windows": (SHELL + ["scripts/fetch-engine.ps1", "LICENSE"], PHONE_ONLY, "PanoCraft-windows-installer"),
    "windows-engine": (CLI + ["scripts/fetch-engine.ps1"], [], "windows-test-panoramas"),
    "windows-app": (SHELL + ["scripts/fetch-engine.ps1", "scripts/e2e_update_windows.mjs"], PHONE_ONLY, None),
    "arm": (CLI + ["android/*"], ["android/jni.sh", "android/signature.sha256"], None),
    "emulated": (SHELL + ["android/*", "scripts/make_test_data.py", "scripts/heic_test.py", "scripts/emulated.sh", "scripts/e2e_android.mjs"], WINDOWS_ONLY + ["android/signature.sha256"], None),
    "apk": (SHELL + ["android/*"], WINDOWS_ONLY, "panocraft-android-apk"),
}
TRY = {"ui", "apk"}


def concerned(job, files):
    depends, unless, _ = JOBS[job]
    any_of = lambda f, patterns: any(fnmatch.fnmatchcase(f, p) for p in patterns)
    return [f for f in files if any_of(f, depends) and not any_of(f, unless)]


def out(*cmd):
    r = subprocess.run(cmd, capture_output=True, text=True, encoding="utf-8")
    return r.stdout if r.returncode == 0 else None


def api(path):
    r = out("gh", "api", f"repos/{os.environ['GITHUB_REPOSITORY']}/{path}")
    return json.loads(r) if r else {}


def description(sha, job):
    """What build.yml says of this job at that commit."""
    text = out("git", "show", f"{sha}:{FLOW}")
    return ((yaml.safe_load(text) or {}).get("jobs") or {}).get(job) if text else None


def succeeded(jobs, name):
    """All of its parts, for a job in several parts: « irregular (drone) »."""
    parts = [j for j in jobs if j["name"] == name or j["name"].startswith(f"{name} (")]
    return bool(parts) and all(j["conclusion"] == "success" for j in parts)


def plan():
    here, ref = os.environ["GITHUB_RUN_ID"], os.environ["GITHUB_REF"]
    head = out("git", "rev-parse", "HEAD").strip()
    run, source, why = {}, {}, {}
    past = []
    # a request from elsewhere is checked entirely
    if os.environ["GITHUB_EVENT_NAME"] in ("push", "workflow_dispatch"):
        for r in api("actions/workflows/build.yml/runs?event=push&per_page=25").get("workflow_runs", []):
            ours = r["head_repository"]["full_name"] == r["repository"]["full_name"]
            if ours and str(r["id"]) != here and out("git", "merge-base", "--is-ancestor", r["head_sha"], head) is not None:
                past.append(r)
    with ThreadPoolExecutor(8) as pool:
        seen = dict(zip([r["id"] for r in past], pool.map(lambda r: api(f"actions/runs/{r['id']}/jobs?per_page=100").get("jobs", []), past)))
    for name, (_, _, artifact) in JOBS.items():
        run[name], source[name], why[name] = True, here, "jamais reussi"
        for r in past:
            if not succeeded(seen[r["id"]], name):
                continue
            changed = out("git", "diff", "--name-only", r["head_sha"], head)
            files = concerned(name, (changed or "").split("\n"))
            if changed is None:
                why[name] = "comparaison impossible"
            elif files:
                why[name] = files[0] + (f" et {len(files) - 1} autres" if len(files) > 1 else "")
            elif description(r["head_sha"], name) != description(head, name):
                why[name] = "sa description a change"
            elif artifact and not any(a["name"] == artifact and not a["expired"] for a in api(f"actions/runs/{r['id']}/artifacts?per_page=100").get("artifacts", [])):
                why[name] = "ses fichiers ne sont plus la"
            else:
                run[name], source[name], why[name] = False, str(r["id"]), f"reussi en {r['head_sha'][:7]}"
            break
    message = out("git", "log", "-1", "--format=%B") or ""
    if "[essai]" in message and ref.startswith("refs/heads/claude/"):
        for name in JOBS:
            if run[name] and name not in TRY:
                run[name], why[name] = False, "essai : pas encore verifie"
    for name in JOBS:
        print(f"{'FAIRE ' if run[name] else 'passer'} {name:15} {why[name]}")
    # what they all start from
    run["data"] = any(run[j] for j in ("core", "irregular", "app-e2e", "windows-engine", "arm", "emulated"))
    run["engine"] = any(run[j] for j in ("arm", "emulated", "apk"))
    with open(os.environ["GITHUB_OUTPUT"], "a") as f:
        f.write(f"run={json.dumps(run)}\nfrom={json.dumps(source)}\n")


def test():
    def jobs(*files):
        return {j for j in JOBS if concerned(j, files)}

    everything = set(JOBS)
    assert jobs("Cargo.lock") == jobs("crates/panocore/src/align.rs") == everything - {"ui"}
    assert jobs("ui/src/lib/Home.svelte") == {"ui", "app-e2e", "windows", "windows-app", "emulated", "apk"}
    assert jobs("src-tauri/tauri.conf.json", "Cargo.toml") == everything
    assert jobs("src-tauri/gen/android/app/src/main/java/app/panocraft/PhonePlugin.kt") == {"emulated", "apk"}
    assert jobs("src-tauri/windows/hooks.nsh") == {"windows", "windows-app"}
    assert jobs("scripts/e2e_android.mjs") == {"emulated"}
    assert jobs("scripts/e2e_update_windows.mjs") == {"windows-app"}
    assert jobs("android/engine/CMakeLists.txt") == {"arm", "emulated", "apk"}
    assert jobs("README.md", "branding/brief.md") == set()
    ok, no = {"conclusion": "success"}, {"conclusion": "failure"}
    assert succeeded([{"name": "irregular (a)", **ok}, {"name": "irregular (b)", **ok}], "irregular")
    assert not succeeded([{"name": "irregular (a)", **ok}, {"name": "irregular (b)", **no}], "irregular")
    assert not succeeded([{"name": "windows-app", **ok}], "windows")
    described = set(yaml.safe_load(open(FLOW, encoding="utf-8"))["jobs"])
    assert described == everything | {"plan", "data", "engine", "release"}, described ^ everything
    print("regles : ok")


if __name__ == "__main__":
    test() if "--test" in sys.argv else plan()
