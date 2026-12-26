#!/bin/bash
# Builds DiffCode.app.
#
#   Scripts/build-app.sh                     the direct download, ad-hoc signed, into ./dist
#   Scripts/build-app.sh --install           …and copy it to /Applications, linking the `dif` command
#   EDITION=appstore Scripts/build-app.sh    the sandboxed Mac App Store edition (no Sparkle, no terminal), into ./dist/appstore
#   ARCH=x86_64 Scripts/build-app.sh         for Intel Macs only (ARCH=arm64: Apple Silicon only; unset: this Mac's)
#   UNIVERSAL=1 Scripts/build-app.sh         an arm64 + x86_64 binary
#   STRIP=0 Scripts/build-app.sh             keep the symbols in the binary (otherwise they go to DiffCode.app.dSYM)
#   LIQUID_GLASS=0 Scripts/build-app.sh      keep the pre-macOS 26 design (otherwise macOS 26 and later show Liquid Glass)
#
# The release scripts (release/macos, release/appstore) call it with:
#   SIGN_IDENTITY="Developer ID Application: …"   sign with that certificate, inside out, never with --deep
#   HARDENED_RUNTIME=1                            hardened runtime and a secure timestamp (notarization needs both)
#   ENTITLEMENTS=path                             the app's entitlements ($(PRODUCT_BUNDLE_IDENTIFIER) is expanded)
#   PROVISIONING_PROFILE=path                     embedded as Contents/embedded.provisionprofile
#   OUTPUT_DIR=path                               where DiffCode.app goes
#
# Version and build number come from release/version.env. The direct download looks for updates only when
# SPARKLE_FEED_URL and SPARKLE_PUBLIC_ED_KEY are set, from the environment or release/macos/AppInfo.local.env.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

# Values from a KEY=value file, without overriding what the environment already set.
load_defaults() {
    [ -f "$1" ] || return 0
    local line key
    while IFS= read -r line || [ -n "$line" ]; do
        line="${line#"${line%%[![:space:]]*}"}"
        [[ -z "$line" || "$line" == \#* ]] && continue
        if [[ "$line" =~ ^([A-Za-z_][A-Za-z0-9_]*)=(.*)$ ]]; then
            key="${BASH_REMATCH[1]}"
            [ -z "${!key+x}" ] && export "$key=${BASH_REMATCH[2]}"
        fi
    done < "$1"
}

EDITION="${EDITION:-direct}"
case "$EDITION" in
    direct) PRODUCT="Dif"; DEFAULT_OUTPUT="$ROOT/dist" ;;
    appstore) PRODUCT="DifAppStore"; DEFAULT_OUTPUT="$ROOT/dist/appstore" ;;
    *) echo "error: EDITION must be direct or appstore" >&2; exit 1 ;;
esac
load_defaults "$ROOT/release/version.env"
[ "$EDITION" = direct ] && load_defaults "$ROOT/release/macos/AppInfo.local.env"

NAME="DiffCode"
BUNDLE_ID="com.nanshanbei.DiffCode"
VERSION="${VERSION:-${MARKETING_VERSION:-0.1.0}}"
BUILD="${BUILD_NUMBER:-1}"
OUTPUT_DIR="${OUTPUT_DIR:-$DEFAULT_OUTPUT}"
APP="$OUTPUT_DIR/$NAME.app"
SIGN_IDENTITY="${SIGN_IDENTITY:--}"
HARDENED_RUNTIME="${HARDENED_RUNTIME:-0}"
ENTITLEMENTS="${ENTITLEMENTS:-}"
# The App Store edition is nothing without its sandbox.
if [ "$EDITION" = appstore ] && [ -z "$ENTITLEMENTS" ]; then
    ENTITLEMENTS="$ROOT/release/appstore/DiffCode.entitlements"
fi
PROVISIONING_PROFILE="${PROVISIONING_PROFILE:-}"
FEED_URL=""
PUBLIC_KEY=""
if [ "$EDITION" = direct ]; then
    FEED_URL="${SPARKLE_FEED_URL:-}"
    PUBLIC_KEY="${SPARKLE_PUBLIC_ED_KEY:-}"
fi

if [ "${UNIVERSAL:-0}" = "1" ]; then
    swift build -c release --product "$PRODUCT" --arch arm64 --arch x86_64
    BIN_DIR="$(swift build -c release --product "$PRODUCT" --arch arm64 --arch x86_64 --show-bin-path)"
elif [ -n "${ARCH:-}" ]; then
    case "$ARCH" in
        arm64|x86_64) ;;
        *) echo "error: ARCH must be arm64 or x86_64" >&2; exit 1 ;;
    esac
    swift build -c release --product "$PRODUCT" --arch "$ARCH"
    BIN_DIR="$(swift build -c release --product "$PRODUCT" --arch "$ARCH" --show-bin-path)"
else
    swift build -c release --product "$PRODUCT"
    BIN_DIR="$(swift build -c release --show-bin-path)"
fi

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN_DIR/$PRODUCT" "$APP/Contents/MacOS/$NAME"
# Back-deployment libraries come from the system; the toolchain's own folder means nothing on another Mac.
while IFS= read -r rpath; do
    case "$rpath" in
        /usr/lib/swift|@loader_path|@executable_path/*) ;;
        *) install_name_tool -delete_rpath "$rpath" "$APP/Contents/MacOS/$NAME" ;;
    esac
# (A universal binary lists each path once per architecture; one delete removes it from all of them.)
done < <(otool -l "$APP/Contents/MacOS/$NAME" | awk '/LC_RPATH/ { getline; getline; print $2 }' | sort -u)
# Liquid Glass: macOS 26 and later draw an app's title bar buttons, menus, popovers and standard controls in the new
# design only when its binary says it was built with the macOS 26 SDK or later. SwiftPM writes the deployment target
# there (14.0) instead of the SDK it built with, which keeps every build in the old design; write the SDK it used.
# LIQUID_GLASS=0 keeps the old design.
if [ "${LIQUID_GLASS:-1}" = "1" ]; then
    MINOS="$(vtool -show-build "$APP/Contents/MacOS/$NAME" | awk '/minos/ { print $2; exit }')"
    STAMPED="$(mktemp -t DiffCode-binary)"
    vtool -set-build-version macos "$MINOS" "$(xcrun --sdk macosx --show-sdk-version)" -replace \
        -output "$STAMPED" "$APP/Contents/MacOS/$NAME"
    mv "$STAMPED" "$APP/Contents/MacOS/$NAME"
    chmod 755 "$APP/Contents/MacOS/$NAME"
fi
# Symbols stay beside the app, not in it: the dSYM turns crash reports back into function names, and the stripped
# binary is about half the size (7.3 → 3.4 MB on arm64). STRIP=0 keeps them in, e.g. to profile a local build.
DSYM="$OUTPUT_DIR/$NAME.app.dSYM"
rm -rf "$DSYM"
if [ "${STRIP:-1}" = "1" ]; then
    dsymutil "$APP/Contents/MacOS/$NAME" -o "$DSYM" >/dev/null || echo "warning: no dSYM for $PRODUCT; crash reports will show addresses only" >&2
    strip -rSTx "$APP/Contents/MacOS/$NAME"
fi
if [ "$EDITION" = direct ]; then
    mkdir -p "$APP/Contents/Frameworks"
    ditto "$BIN_DIR/Sparkle.framework" "$APP/Contents/Frameworks/Sparkle.framework"
fi
# Third-party notices: the licenses of SwiftTerm, Zstandard and Sparkle ask for their text to go with every copy. Taken
# from where the code itself is, so they always match the versions linked in; the About panel shows them (Acknowledgements).
# No license, no build: an app without them must not ship.
LICENSES="$APP/Contents/Resources/Licenses"
mkdir -p "$LICENSES"
copy_license() {
    [ -s "$2" ] || { echo "error: the license of $1 is missing ($2); run 'swift package resolve'" >&2; exit 1; }
    cp "$2" "$LICENSES/$1.txt"
}
copy_license SwiftTerm "$ROOT/.build/checkouts/SwiftTerm/LICENSE"
copy_license Zstandard "$ROOT/Sources/CZstd/LICENSE"
if [ "$EDITION" = direct ]; then
    copy_license Sparkle "$ROOT/.build/artifacts/sparkle/Sparkle/LICENSE"
fi
# The `dif` and `diffcode` commands link into /usr/local/bin, which the App Store edition can neither do nor offer.
if [ "$EDITION" = direct ]; then
    cp "$ROOT/Scripts/dif" "$APP/Contents/Resources/dif"
    cp "$ROOT/Scripts/diffcode" "$APP/Contents/Resources/diffcode"
    chmod +x "$APP/Contents/Resources/dif" "$APP/Contents/Resources/diffcode"
    # Finder's Services menu names the service in the language of the Mac.
    mkdir -p "$APP/Contents/Resources/en.lproj" "$APP/Contents/Resources/zh-Hans.lproj"
    printf '"Open in DiffCode" = "Open in DiffCode";\n' > "$APP/Contents/Resources/en.lproj/ServicesMenu.strings"
    printf '"Open in DiffCode" = "在 DiffCode 中打开";\n' > "$APP/Contents/Resources/zh-Hans.lproj/ServicesMenu.strings"
fi

ICONSET="$(mktemp -d)/AppIcon.iconset"
swift "$ROOT/Scripts/make-icon.swift" "$ICONSET"
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"
# Smooth gradients kept as 32-bit PNGs weigh 1.3 MB, a fifth of the download. pngquant at quality 90-98 looks the same
# (a quarter of a megabyte); a PNG it cannot bring within that quality stays as it was. iconutil stores them as 32-bit
# PNGs again, so make-icon.swift swaps the large ones in afterwards.
if command -v pngquant >/dev/null 2>&1; then
    pngquant --quality=90-98 --speed 1 --strip --force --ext .png "$ICONSET"/*.png || true
    swift "$ROOT/Scripts/make-icon.swift" --swap "$APP/Contents/Resources/AppIcon.icns" "$ICONSET"
else
    echo "warning: pngquant not found (brew install pngquant): the icon stays uncompressed, 1 MB more" >&2
fi
rm -rf "$(dirname "$ICONSET")"

# A smaller heap for the app's own process (see AppEnvironment.ownProcessOnlyKeys; git and the terminal do not get
# it): measured on a 4,800-file repository, 30 instead of 38 MB at launch and 49 instead of 74 MB after browsing the
# Log, the graph and a search, for about 2 ms more to open a 7,700-line diff. LaunchServices applies it, so it holds
# for Finder, the Dock, `open` and the `dif` command, not for the binary run directly.
EXTRA_KEYS="    <key>LSEnvironment</key><dict><key>MallocSpaceEfficient</key><string>1</string></dict>
"
# The AI service a user sets up for commit messages (#123) may be on this Mac or the local network (Ollama), where it
# speaks plain http; everywhere else App Transport Security keeps asking for https (macOS 27 allows these addresses
# without the key too). The other key is the reason macOS shows when it asks about the local network. Not in the App
# Store edition, which has no AI.
if [ "$EDITION" = direct ]; then
    EXTRA_KEYS+="    <key>NSAppTransportSecurity</key><dict><key>NSAllowsLocalNetworking</key><true/></dict>
    <key>NSLocalNetworkUsageDescription</key><string>For an AI service on your local network, if you set one up in Settings.</string>
"
fi
# Keys that only one edition has.
if [ -n "$FEED_URL" ] && [ -n "$PUBLIC_KEY" ]; then
    EXTRA_KEYS+="    <key>SUFeedURL</key><string>$FEED_URL</string>
    <key>SUPublicEDKey</key><string>$PUBLIC_KEY</string>
"
fi
# A folder in a window of its own (#27): Finder's Services ▸ Open in DiffCode, and the diffcode:// links the
# `diffcode` command hands folders over with. Not in the App Store edition, which has no command to install.
if [ "$EDITION" = direct ]; then
    EXTRA_KEYS+="    <key>CFBundleURLTypes</key>
    <array>
        <dict>
            <key>CFBundleURLName</key><string>$BUNDLE_ID.open</string>
            <key>CFBundleURLSchemes</key><array><string>diffcode</string></array>
        </dict>
    </array>
    <key>NSServices</key>
    <array>
        <dict>
            <key>NSMenuItem</key><dict><key>default</key><string>Open in DiffCode</string></dict>
            <key>NSMessage</key><string>openInDiffCode</string>
            <key>NSPortName</key><string>$NAME</string>
            <key>NSRequiredContext</key><dict/>
            <key>NSSendFileTypes</key><array><string>public.folder</string></array>
        </dict>
    </array>
"
fi
if [ "$EDITION" = appstore ]; then
    # What Xcode records about the build; App Store Connect checks the SDK and toolchain from these.
    SDK_VERSION="$(xcrun --sdk macosx --show-sdk-version)"
    SDK_BUILD="$(xcrun --sdk macosx --show-sdk-build-version)"
    XCODE_VERSION="$(xcodebuild -version | awk '/^Xcode/ { print $2 }')"
    XCODE_BUILD="$(xcodebuild -version | awk '/^Build version/ { print $3 }')"
    XCODE_NUMBER="$(printf '%s' "$XCODE_VERSION" | awk -F. '{ printf "%02d%d%d", $1, $2, $3 }')"
    EXTRA_KEYS+="    <key>ITSAppUsesNonExemptEncryption</key><false/>
    <key>CFBundleSupportedPlatforms</key><array><string>MacOSX</string></array>
    <key>DTPlatformName</key><string>macosx</string>
    <key>DTPlatformVersion</key><string>$SDK_VERSION</string>
    <key>DTPlatformBuild</key><string>$SDK_BUILD</string>
    <key>DTSDKName</key><string>macosx$SDK_VERSION</string>
    <key>DTSDKBuild</key><string>$SDK_BUILD</string>
    <key>DTXcode</key><string>$XCODE_NUMBER</string>
    <key>DTXcodeBuild</key><string>$XCODE_BUILD</string>
    <key>DTCompiler</key><string>com.apple.compilers.llvm.clang.1_0</string>
    <key>BuildMachineOSBuild</key><string>$(sw_vers -buildVersion)</string>
"
fi

# Finder's Open With lists DiffCode for folders, text and code, without taking over what a double click opens. An app that
# claims a file's own type or extension comes before all that claim text as a whole, whatever their rank, so DiffCode
# claims (Tests/DifTests/OpenWithTests.swift keeps the lists complete):
# - text as a whole, as TextEdit does, whose rank puts it first: every kind of text macOS knows, .md and .java among it;
# - by extension, only what TextEdit does not open, and as a viewer: any editor that claims the same comes first. Only .ts
#   is taken from another app, QuickTime Player, as macOS knows it for a video stream.
# Some kinds of text macOS knows only once Xcode is there, and gives to TextEdit then. They are described here in Xcode's
# words, for a Mac without it, and not claimed by extension, which would take them from TextEdit. So is Markdown, which
# macOS 15 does not know.
BY_EXTENSION="ts jsx cjs cts vue svelte kt kts aidl gradle groovy go rs cs dart lua bzl bazel pyi pyw podspec gemspec rake fish \
ps1 psm1 psd1 bat cmd metal glsl vert frag scss less sass json5 jsonc webmanifest map arb cmake plist storyboard xib iml \
xsd xsl xslt pom csproj jsp xaml vcxproj props targets resx manifest properties conf env pro gitconfig editorconfig lock \
mdx mdown mkd mkdn rst adoc tex scala clj ex exs erl hs jl tf hcl graphql nix zig asm"
# Identifier, description, parent type, extensions.
DESCRIBED="net.daringfireball.markdown|Markdown|public.plain-text|md markdown
com.microsoft.typescript|TypeScript Source|public.source-code|tsx
org.iso.sql|SQL Source|public.source-code|sql
public.protobuf-source|Protocol Buffer Source|public.source-code|proto
com.microsoft.hlsl|HLSL Source|public.source-code|hlsl
public.toml|TOML/Configuration File|public.text|toml cfg
com.microsoft.ini|Initialization File|public.text|ini"
plist_strings() { printf '<string>%s</string>' "$@"; }
TYPES=""
while IFS='|' read -r type description parent extensions; do
    # shellcheck disable=SC2086  # A list of extensions, split on purpose.
    TYPES+="        <dict>
            <key>UTTypeIdentifier</key><string>$type</string>
            <key>UTTypeDescription</key><string>$description</string>
            <key>UTTypeConformsTo</key><array><string>$parent</string></array>
            <key>UTTypeTagSpecification</key>
            <dict><key>public.filename-extension</key><array>$(plist_strings $extensions)</array></dict>
        </dict>
"
done <<< "$DESCRIBED"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>$NAME</string>
    <key>CFBundleDisplayName</key><string>$NAME</string>
    <key>CFBundleExecutable</key><string>$NAME</string>
    <key>CFBundleIdentifier</key><string>$BUNDLE_ID</string>
    <key>CFBundleIconFile</key><string>AppIcon</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>CFBundleShortVersionString</key><string>$VERSION</string>
    <key>CFBundleVersion</key><string>$BUILD</string>
    <key>CFBundleDevelopmentRegion</key><string>en</string>
    <key>CFBundleLocalizations</key><array><string>en</string><string>zh-Hans</string></array>
    <key>LSMinimumSystemVersion</key><string>14.0</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
    <key>NSHumanReadableCopyright</key><string>© $(date +%Y) DiffCode</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSPrincipalClass</key><string>NSApplication</string>
    <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
$EXTRA_KEYS    <key>CFBundleDocumentTypes</key>
    <array>
        <dict>
            <key>CFBundleTypeName</key><string>Folder</string>
            <key>CFBundleTypeRole</key><string>Viewer</string>
            <key>LSHandlerRank</key><string>Alternate</string>
            <key>LSItemContentTypes</key><array><string>public.folder</string></array>
        </dict>
        <dict>
            <key>CFBundleTypeName</key><string>Text</string>
            <key>CFBundleTypeRole</key><string>Editor</string>
            <key>LSHandlerRank</key><string>Alternate</string>
            <key>LSItemContentTypes</key><array><string>public.text</string></array>
        </dict>
        <dict>
            <key>CFBundleTypeName</key><string>Source File</string>
            <key>CFBundleTypeRole</key><string>Viewer</string>
            <key>LSHandlerRank</key><string>Alternate</string>
            <key>CFBundleTypeExtensions</key><array>$(plist_strings $BY_EXTENSION)</array>
        </dict>
    </array>
    <key>UTImportedTypeDeclarations</key>
    <array>
$TYPES    </array>
</dict>
</plist>
PLIST
plutil -lint -s "$APP/Contents/Info.plist"

if [ -n "$PROVISIONING_PROFILE" ]; then
    cp "$PROVISIONING_PROFILE" "$APP/Contents/embedded.provisionprofile"
fi

# Signing, inside out. Never --deep: it would sign Sparkle's helpers with the app's entitlements.
SIGN_ARGS=(--force --sign "$SIGN_IDENTITY")
if [ "$HARDENED_RUNTIME" = "1" ]; then
    SIGN_ARGS+=(--options runtime --timestamp)
fi
if [ "$EDITION" = direct ]; then
    SPARKLE="$APP/Contents/Frameworks/Sparkle.framework/Versions/B"
    codesign "${SIGN_ARGS[@]}" "$SPARKLE/XPCServices/Installer.xpc"
    codesign "${SIGN_ARGS[@]}" --preserve-metadata=entitlements "$SPARKLE/XPCServices/Downloader.xpc"
    codesign "${SIGN_ARGS[@]}" "$SPARKLE/Autoupdate"
    codesign "${SIGN_ARGS[@]}" "$SPARKLE/Updater.app"
    codesign "${SIGN_ARGS[@]}" "$APP/Contents/Frameworks/Sparkle.framework"
fi
APP_SIGN_ARGS=("${SIGN_ARGS[@]}")
if [ -n "$ENTITLEMENTS" ]; then
    EXPANDED="$(mktemp -t dif-entitlements)"
    sed "s|\$(PRODUCT_BUNDLE_IDENTIFIER)|$BUNDLE_ID|g" "$ENTITLEMENTS" > "$EXPANDED"
    APP_SIGN_ARGS+=(--entitlements "$EXPANDED")
fi
codesign "${APP_SIGN_ARGS[@]}" "$APP"
[ -n "$ENTITLEMENTS" ] && rm -f "$EXPANDED"
codesign --verify --deep --strict "$APP"

echo "Built $APP ($EDITION, $VERSION ($BUILD), $(du -sh "$APP" | cut -f1))"

if [ "${1:-}" = "--install" ]; then
    [ "$EDITION" = direct ] || { echo "error: --install is for the direct download" >&2; exit 1; }
    rm -rf "/Applications/$NAME.app"
    cp -R "$APP" "/Applications/$NAME.app"
    echo "Installed /Applications/$NAME.app"
    # The app was called Dif before; a copy under the old name has the same identifier and would compete with this one.
    [ -d "/Applications/Dif.app" ] && echo "note: /Applications/Dif.app is the same app under its old name; delete it."
    BIN_DIR="${DIF_BIN_DIR:-/usr/local/bin}"
    if [ -w "$BIN_DIR" ] || mkdir -p "$BIN_DIR" 2>/dev/null; then
        ln -sf "/Applications/$NAME.app/Contents/Resources/dif" "$BIN_DIR/dif"
        echo "Linked $BIN_DIR/dif"
    else
        echo "To get the \`dif\` command:  sudo ln -sf /Applications/$NAME.app/Contents/Resources/dif $BIN_DIR/dif"
    fi
fi
