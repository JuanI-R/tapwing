#!/usr/bin/env bash
# Builds and signs ../tapwing.apk. Needs Java 17 and the Android SDK (ANDROID_HOME, or C:\Android).
set -euo pipefail
cd "$(dirname "$0")"
JAVA_HOME="${JAVA_HOME_17:-$(ls -d "/c/Program Files/Microsoft"/jdk-17* | tail -1)}"
export JAVA_HOME PATH="$JAVA_HOME/bin:$PATH"
SDK="${ANDROID_HOME:-C:/Android}"
BT="$SDK/build-tools/36.0.0"
LIB="$SDK/platforms/android-36/android.jar"
rm -rf out && mkdir -p out/classes key

# The key stays on this PC. If it is lost, updating means uninstalling first.
if [ ! -f key/tapwing.p12 ]; then
  head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n' > key/password.txt
  keytool -genkeypair -keystore key/tapwing.p12 -storetype PKCS12 -storepass:file key/password.txt \
    -alias tapwing -keyalg RSA -keysize 3072 -validity 20000 -dname "CN=Tapwing"
fi

"$BT/aapt2.exe" compile --dir res -o out/res.zip
"$BT/aapt2.exe" link -I "$LIB" --manifest AndroidManifest.xml -o out/base.apk out/res.zip
javac -encoding UTF-8 -Xlint:all,-options -source 8 -target 8 -bootclasspath "$LIB;$BT/core-lambda-stubs.jar" -d out/classes src/ar/tapwing/*.java
(cd out/classes && jar cf ../classes.jar .)
java -cp "$BT/lib/d8.jar" com.android.tools.r8.D8 --release --min-api 30 --lib "$LIB" --output out out/classes.jar
(cd out && jar uf base.apk classes.dex)
"$BT/zipalign.exe" -f 4 out/base.apk out/aligned.apk
java -jar "$BT/lib/apksigner.jar" sign --ks key/tapwing.p12 --ks-pass file:key/password.txt --out ../tapwing.apk out/aligned.apk
java -jar "$BT/lib/apksigner.jar" verify --verbose ../tapwing.apk | head -4
rm -f ../tapwing.apk.idsig
ls -la ../tapwing.apk
