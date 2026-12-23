#!/usr/bin/env bash
set -euo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
JAVA="$DIR/jre/bin/java"
if [ ! -x "$JAVA" ]; then
    JAVA="java"
fi
RUNTIME_JAR="$DIR/suwayomi/Suwayomi-Server-v2.4.2373.jar"
XMLPULL="$DIR/suwayomi/libs/xmlpull-1.1.3.4a.jar"
if [ ! -f "$RUNTIME_JAR" ]; then
    echo "Missing $RUNTIME_JAR" >&2
    exit 1
fi
mkdir -p "$DIR/suwayomi-classes"
rm -f "$DIR/suwayomi-classes/mikeyomibridge/SuwayomiMain.class"
rm -rf "$DIR/suwayomi-classes/keiyoushi"
find "$DIR/suwayomi-src" -name '*.java' -print > "$DIR/suwayomi-sources.txt"
"$JAVA" -jar "$DIR/ecj.jar" -nowarn -encoding UTF-8 -source 17 -target 17 \
    -cp "$RUNTIME_JAR:$XMLPULL" -d "$DIR/suwayomi-classes" @"$DIR/suwayomi-sources.txt"
if [ ! -f "$DIR/suwayomi-classes/mikeyomibridge/SuwayomiMain.class" ]; then
    echo "SuwayomiMain.class was not produced" >&2
    exit 1
fi
mkdir -p "$DIR/suwayomi-classes/META-INF/services"
echo "mikeyomibridge.InlineMainDispatcherFactory" > "$DIR/suwayomi-classes/META-INF/services/kotlinx.coroutines.internal.MainDispatcherFactory"

if [ -f "$DIR/suwayomi-patch/JarPatch.java" ]; then
    mkdir -p "$DIR/suwayomi-patch/classes"
    "$JAVA" -jar "$DIR/ecj.jar" -nowarn -encoding UTF-8 -source 17 -target 17 \
        -cp "$RUNTIME_JAR" -d "$DIR/suwayomi-patch/classes" "$DIR/suwayomi-patch/JarPatch.java"
    "$JAVA" -cp "$DIR/suwayomi-patch/classes:$RUNTIME_JAR" JarPatch patch "$RUNTIME_JAR" \
        "xyz/nulldev/androidcompat/webkit/KcefWebViewProvider" stopLoading "()V" "$DIR/suwayomi-classes"
fi

if [ -f "$DIR/suwayomi-overlay-src/keiyoushi/c/a.java" ]; then
    mkdir -p "$DIR/suwayomi-overlay-classes"
    rm -f "$DIR/suwayomi-overlay-classes/keiyoushi/c/a.class"
    "$JAVA" -jar "$DIR/ecj.jar" -nowarn -encoding UTF-8 -source 17 -target 17 \
        -cp "$RUNTIME_JAR:$DIR/suwayomi-classes:$XMLPULL" \
        -d "$DIR/suwayomi-overlay-classes" "$DIR/suwayomi-overlay-src/keiyoushi/c/a.java"
    if [ ! -f "$DIR/suwayomi-overlay-classes/keiyoushi/c/a.class" ]; then
        echo "Overlay controller class was not produced" >&2
        exit 1
    fi
fi
echo "Suwayomi worker compiled to $DIR/suwayomi-classes"
