#!/usr/bin/env bash
# Sanity-checks a built APK: package id, minSdk, the network helper for every ABI, signature.
#   android/check-apk.sh path/to/app.apk
set -euo pipefail
apk=${1:?usage: check-apk.sh APK}
bt=$(ls -d "$ANDROID_HOME"/build-tools/* | sort -V | tail -1)
badging=$("$bt/aapt2" dump badging "$apk")
echo "$badging" | grep -E "^package:|sdkVersion"
echo "$badging" | grep -q "name='net.freedom8964.ulb'" || { echo "unexpected package id"; exit 1; }
for abi in arm64-v8a armeabi-v7a x86_64; do
    unzip -l "$apk" | grep -q "lib/$abi/libulbwarp.so" || { echo "missing network helper for $abi"; exit 1; }
    unzip -l "$apk" | grep -q "lib/$abi/libnaive.so" || { echo "missing NaiveProxy client for $abi"; exit 1; }
done
"$bt/apksigner" verify --print-certs "$apk" | head -3
echo "APK OK: $apk"
