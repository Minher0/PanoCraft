#!/usr/bin/env bash
# scripts/apt.sh <packages…> : installs them on a GitHub machine, whose mirror
# sometimes stops answering in the middle: it is then asked again.
opts=(-o Acquire::Retries=3 -o Acquire::http::Timeout=20 -o Acquire::https::Timeout=20 -o DPkg::Lock::Timeout=60)
for try in 1 2 3; do
  sudo timeout 90 apt-get "${opts[@]}" update &&
    sudo timeout 240 apt-get "${opts[@]}" install -y --no-install-recommends "$@" && exit 0
  echo "nouvel essai"; sudo dpkg --configure -a; sleep 10
done
exit 1
