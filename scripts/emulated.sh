#!/usr/bin/env bash
# An emulated Android 14 for scripts/e2e_android.mjs, whose arguments these are:
#   scripts/emulated.sh app-debug.apk <photos> <out>
# The emulator itself crashes now and then: the test then starts again, on a new
# device. A failure of the application is a failure.
set -uo pipefail
out=${*: -1}
image="system-images;android-34;default;x86_64"
export PATH=$ANDROID_HOME/platform-tools:$ANDROID_HOME/emulator:$(ls -d "$ANDROID_HOME"/cmdline-tools/*/bin | tail -1):$PATH
export ANDROID_AVD_HOME=$HOME/avd
mkdir -p "$ANDROID_AVD_HOME" "$out"
(yes || true) | sdkmanager --install emulator platform-tools "$image" > /dev/null
for try in 1 2 3; do
  echo "=== essai $try"
  echo no | avdmanager create avd --force -n essai -k "$image" -d pixel_6 > /dev/null
  emulator -avd essai -no-window -no-audio -no-boot-anim -no-snapshot -wipe-data -no-metrics -gpu swiftshader_indirect -memory 6144 -cores 4 -partition-size 8000 > "$out/emulator.log" 2>&1 &
  machine=$!
  timeout 120 adb wait-for-device && timeout 300 adb shell 'while [ "$(getprop sys.boot_completed)" != 1 ]; do sleep 2; done'
  sleep 20 # the first start goes on for a while after "completed"
  node "$(dirname "$0")/e2e_android.mjs" "$@"
  result=$?
  sleep 3
  if kill -0 $machine 2> /dev/null; then
    kill $machine; wait $machine 2> /dev/null
    exit $result
  fi
  wait $machine
  echo "l'emulateur est tombe (code $?)"; tail -5 "$out/emulator.log"
  [ $result = 0 ] && exit 0
  adb kill-server; sleep 5
done
exit 1
