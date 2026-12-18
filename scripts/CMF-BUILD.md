# Building the CMF edition from original Metrolist

Use Python 3.10+, Git, Temurin 25, and the Android SDK and NDK required by the target Metrolist checkout. Run from the fork root. Choose a new output directory outside the fork. The script only builds a debug APK. It never installs, launches, or flashes anything.

```sh
python scripts/build-cmf.py ../metrolist-cmf
```

The default base is MetrolistGroup/Metrolist at `4d9adbe9a0d5beab1305a0999452328f068a3726`. The fork labels its build 14.2.2. The original base labels itself 14.0.1. The script uses the fork's Android sources and the two bundled packages in `android/androidApp/src/main/assets`. Update the watch package there after rebuilding it. The loader is independent.

The output is `androidApp/build/outputs/apk/debug/androidApp-debug.apk` in the destination. Use the same signing key for updates. Use `--gradle PATH` to select a local Gradle executable and `--offline` for cached Gradle dependencies. Git still needs access to any missing objects and submodules.

## Checking a newer release

```sh
git -C ../metrolist-cmf fetch origin main
python scripts/build-cmf.py ../metrolist-cmf --ref origin/main --check
```

The check reads committed source objects and prints the resolved SHA. To build a candidate, supply that SHA instead of a moving branch in a **new directory**.

```sh
python scripts/build-cmf.py ../metrolist-candidate --ref COMMIT_SHA
```

Use `--prepare` to inspect a merged checkout before compiling. The script refuses to apply over local edits. It keeps the newer release's version and signing rules, merges selected Android and shared player hooks, and adds the CMF files. It stops on merge conflicts or unknown audio hooks. Review changed audio processor ordering, routing, settings and permissions before distribution. A clean merge does not confirm API or device compatibility.

Record the upstream SHA, fork revision, watch package hashes, toolchain and signing configuration for each release. This reproduces the source integration. Debug APK bytes can vary with signing, packaging and build caches.
