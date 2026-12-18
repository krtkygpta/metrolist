"""Apply the CMF Android integration to a clean upstream clone. Never installs or starts an app."""
import argparse
import os
from pathlib import Path
import re
import subprocess
import tempfile

BASE = "4d9adbe9a0d5beab1305a0999452328f068a3726"
URL = "https://github.com/MetrolistGroup/Metrolist.git"
SOURCE = Path(__file__).resolve().parents[1] / "android"
ANDROID = "androidApp/src/main/kotlin/com/metrolist/android/"
SHARED = "shared/src/commonMain/kotlin/com/metrolist/shared/ui/"
HOOKS = [
    "gradle.properties", "androidApp/build.gradle.kts", "androidApp/src/main/AndroidManifest.xml",
    "shared/src/commonMain/composeResources/values/strings.xml",
    SHARED + "settings/MetrolistSettingsRegistry.kt",
    SHARED + "settings/SettingsRegistrySchema.kt",
    *[SHARED + "player/" + f + ".kt" for f in ("PlayerPlatform", "PlayerLayout", "PlayerScreen")],
    *[ANDROID + f + ".kt" for f in (
        "ui/theme/PlayerColorExtractor", "App", "playback/AndroidPlaybackPlayer", "playback/AudioOutputDiagnostics",
        "playback/ExoPlaybackPlayer", "playback/PlayerConnection",
        "ui/screens/SettingsScreen", "ui/player/AndroidPlayerPlatform",
    )],
]
ADDITIONS = [
    ANDROID + "ui/screens/settings/WatchLinkScreen.kt",
    "androidApp/src/main/assets/metrolist.wp2app",
    "androidApp/src/main/assets/loader.wp2app",
    *sorted(p.relative_to(SOURCE).as_posix() for src in ("main", "test")
            for p in (SOURCE / ANDROID.replace("/main/", f"/{src}/") / "watch").glob("*.kt")),
]


def merge(name, old, new, fork):
    if new == old or new == fork:
        return fork
    if old == fork:
        return new
    with tempfile.TemporaryDirectory() as tmp:
        files = [Path(tmp) / n for n in ("upstream", "base", "cmf")]
        for path, content in zip(files, (new, old, fork)):
            path.write_bytes(content)
        result = subprocess.run(["git", "merge-file", "-p", *files], stdout=subprocess.PIPE)
        if result.returncode:
            print("Conflict:", name)
            return None
        return result.stdout


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="New directory or clean Metrolist checkout")
    parser.add_argument("--ref", default=BASE, help="Commit SHA, tag or origin/main")
    parser.add_argument("--check", action="store_true", help="Check merges without modifying source files")
    parser.add_argument("--prepare", action="store_true", help="Apply and initialize submodules without building")
    parser.add_argument("--offline", action="store_true", help="Use cached Gradle dependencies")
    parser.add_argument("--gradle", type=Path, help="Use a local Gradle installation instead of the wrapper")
    args = parser.parse_args()
    dest = args.directory.resolve()
    if not dest.exists():
        subprocess.run(["git", "clone", "--filter=blob:none", URL, dest], check=True)
    if not (dest / ".git").exists() or dest == SOURCE:
        raise SystemExit("Use a dedicated upstream clone.")

    def git(*cmd):
        return subprocess.check_output(["git", "-C", dest, *cmd])

    if not args.check and git("status", "--porcelain").strip():
        raise SystemExit("Checkout has local changes. Use a clean directory.")
    if args.ref.startswith("-"):
        raise SystemExit("Invalid revision")
    ref = git("rev-parse", "--verify", args.ref + "^{commit}").decode().strip()
    print("Upstream", ref, flush=True)
    planned = {}
    failures = []
    def source_at(commit, name):
        return git("show", commit + ":" + name).replace(b"\r\n", b"\n")

    for name in HOOKS:
        try:
            old, new = source_at(BASE, name), source_at(ref, name)
        except subprocess.CalledProcessError:
            failures.append(name)
            continue
        target = new
        fork = (SOURCE / name).read_bytes().replace(b"\r\n", b"\n")
        if name in ("androidApp/build.gradle.kts", "gradle.properties"):
            # Keep upstream versioning and signing on later releases.
            if ref != BASE:
                continue
        if name.endswith("/SettingsRegistrySchema.kt") and new != old:
            anchor = b"    ANDROID_AUTO,\n"
            if new.count(anchor) != 1 or b"    WATCH,\n" in new:
                failures.append(name)
                continue
            planned[name] = new.replace(anchor, anchor + b"    WATCH,\n")
            continue
        if name.endswith("/strings.xml") and new != old:
            # Both projects append strings immediately above the closing tag.
            import xml.etree.ElementTree as ET
            start = re.search(rb'    <string name="watch_(play_on|link_title)">', fork)
            if not start or new.count(b"</resources>") != 1:
                failures.append(name)
                continue
            extra = fork[start.start():fork.rindex(b"</resources>")]
            keys = {x.get("name") for x in ET.fromstring(new)}
            if any(x.get("name") in keys for x in ET.fromstring(b"<resources>" + extra + b"</resources>")):
                failures.append(name)
                continue
            planned[name] = new.replace(b"</resources>", extra + b"</resources>")
            continue
        if name.endswith("/ExoPlaybackPlayer.kt") and new != old:
            output_guard = b"watchOutput" in fork
            if not all(token in fork for token in (b"/** The device the AudioTrack really routes", b"private var offloadFailed", b"request dropped:", b"request: song=")):
                failures.append(name)
                continue
            # Keep the target's session creation, crossfade and offload policy.
            # Apply the CMF guard to every active audio sink, including new fade players.
            for a, b in (
                (b'    private var exo = createPlayer()', b'    @Volatile\n    private var exo: ExoPlayer = createPlayer()'),
                (b'player === exo && normalizationGain != null &&', b'!watchOutput && player === exo && normalizationGain != null &&'),
                (b'effectivePlaybackVolume(_volume.value, audioOutputEnabled)', b'effectivePlaybackVolume(_volume.value, audioOutputEnabled && !watchOutput)'),
            ):
                fork = fork.replace(b, a)
            off = fork.index(b"\n    /** The device the AudioTrack really routes")
            end = fork.index(b"    private var offloadFailed", off)
            fields = fork[off:end]
            fork = fork[:off] + fork[end:]
            start = fork.index(b"        if (song == null) {\n            Timber.i(\"request dropped:")
            end = fork.index(b"\n", fork.index(b'Timber.i("request: song=', start))
            fork = fork[:start] + b"        song ?: return" + fork[end:]
            guard = re.findall(rb"player === exo && normalization(?:Gain|Processors\[player\]) != null &&", new)
            sink = b"effectivePlaybackVolume(_volume.value, audioOutputEnabled)"
            field = b"    private var preferredAudioDevice: AudioDeviceInfo? = null\n"
            exo = b"    private var exo = createPlayer()"
            if new.count(field) != 1:
                failures.append(name)
                continue
            new = new.replace(field, field + fields)
            if output_guard:
                if len(guard) != 1 or new.count(exo) != 1 or new.count(sink) not in (2, 3):
                    failures.append(name)
                    continue
                new = new.replace(guard[0], b"!watchOutput && " + guard[0])
                new = new.replace(sink, sink[:-1] + b" && !watchOutput)")
                new = new.replace(exo, b"    @Volatile\n    private var exo: ExoPlayer = createPlayer()")
        result = merge(name, old, new, fork)
        if result is None:
            failures.append(name)
        elif result != target:
            planned[name] = result
    tracked = set(git("ls-tree", "-r", "--name-only", ref).decode().splitlines())
    for name in ADDITIONS:
        if name in tracked or (not args.check and (dest / name).exists()):
            failures.append(name)
        else:
            planned[name] = (SOURCE / name).read_bytes()
    if failures:
        raise SystemExit("No files applied. Review upstream changes in:\n" + "\n".join(failures))
    print(len(planned), "files ready")
    if args.check:
        return
    git("checkout", "--detach", ref)
    git("submodule", "update", "--init", "--recursive", "--depth=1")
    for name in planned:
        path = dest / name
        if not path.resolve().is_relative_to(dest) or path.is_symlink():
            raise SystemExit("Unexpected path " + name)
    for name, content in planned.items():
        path = dest / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(content)
    if args.prepare:
        return
    gradle = args.gradle or dest / ("gradlew.bat" if os.name == "nt" else "gradlew")
    subprocess.run([gradle.resolve(), ":androidApp:assembleDebug", "--max-workers=2", "--no-parallel",
                    *(["--offline"] if args.offline else [])], cwd=dest, check=True)
    apk = dest / "androidApp/build/outputs/apk/debug/androidApp-debug.apk"
    print(apk, hashlib.sha256(apk.read_bytes()).hexdigest())


if __name__ == "__main__":
    main()
