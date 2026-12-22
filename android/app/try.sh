#!/usr/bin/env bash
# Runs the trial APK on the connected device or emulator, on a folder of files.
#   try.sh app.apk <folder> <size 0-2> <empty areas 0-2> <where to put the results>
set -euo pipefail
APK=$1 DIR=$2 OUT=$5 P=app.panocraft.essai
D=/sdcard/Android/data/$P/files
mkdir -p "$OUT"
adb install -r "$APK"
adb shell am start -W -n "$P/.MainActivity" >/dev/null; sleep 3; adb shell am force-stop "$P"
adb shell rm -rf "$D/essai" "$D/panorama.jpg" "$D/compte-rendu.txt"; adb shell mkdir -p "$D/essai"
adb push "$DIR"/* "$D/essai/" >/dev/null
adb logcat -c || true
adb shell am start -n "$P/.MainActivity" --es essai essai --ei taille "$3" --ei vide "$4"
for i in $(seq "${LIMIT:-180}"); do
  sleep 5
  [ "$i" = 4 ] && adb exec-out screencap -p > "$OUT/pendant.png"
  adb shell ls "$D/compte-rendu.txt" >/dev/null 2>&1 && break
done
sleep 2
adb exec-out screencap -p > "$OUT/fin.png"
adb pull "$D/compte-rendu.txt" "$OUT/" || { adb logcat -d | tail -80; exit 1; }
adb pull "$D/panorama.jpg" "$OUT/" || true
cat "$OUT/compte-rendu.txt"
grep -q "^Réussi" "$OUT/compte-rendu.txt"
