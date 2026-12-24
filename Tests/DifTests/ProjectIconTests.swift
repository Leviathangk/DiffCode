import AppKit
import XCTest
@testable import DifKit

final class ProjectIconTests: XCTestCase {
    private var root: URL!

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("icon-\(UUID().uuidString)/weather-app")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: root.deletingLastPathComponent())
    }

    /// A file that starts as a PNG of `width`×`height` does (only the header: enough to be judged).
    private func png(_ path: String, _ width: Int, _ height: Int? = nil) throws {
        var bytes: [UInt8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, 0x49, 0x48, 0x44, 0x52]
        for value in [width, height ?? width] { bytes += [UInt8(value >> 24 & 255), UInt8(value >> 16 & 255), UInt8(value >> 8 & 255), UInt8(value & 255)] }
        bytes += [8, 6, 0, 0, 0]
        try write(path, Data(bytes))
    }

    private func write(_ path: String, _ data: Data) throws {
        let url = root.appendingPathComponent(path)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try data.write(to: url)
    }

    private func write(_ path: String, _ text: String) throws { try write(path, Data(text.utf8)) }

    private var found: [String] { ProjectIcon.candidates(in: root).map(\.path) }

    func testPatternsSpellOutTheirChoicesAndMatchAnyCase() {
        XCTAssertEqual(ProjectIcon.expand("{,a/}x.{png,ico}"), ["x.png", "x.ico", "a/x.png", "a/x.ico"])
        XCTAssertTrue(ProjectIcon.wildcard("mipmap-*", matches: "MIPMAP-xxhdpi"))
        XCTAssertTrue(ProjectIcon.wildcard("AppIcon*.appiconset", matches: "AppIcon.appiconset"))
        XCTAssertTrue(ProjectIcon.wildcard("*.png", matches: "Icon-App-60x60@2x.png"))
        XCTAssertFalse(ProjectIcon.wildcard("mipmap-*", matches: "drawable-hdpi"))
    }

    func testAnAndroidAppsLauncherIconInTheDensityThatSuitsTheList() throws {
        for (density, size) in [("mdpi", 48), ("hdpi", 72), ("xhdpi", 96), ("xxhdpi", 144), ("xxxhdpi", 192)] {
            try png("app/src/main/res/mipmap-\(density)/ic_launcher.png", size)
        }
        try write("app/src/main/res/mipmap-anydpi-v26/ic_launcher.xml", "<adaptive-icon/>")
        XCTAssertEqual(found.first, "app/src/main/res/mipmap-xxhdpi/ic_launcher.png")
        XCTAssertEqual(found.last, "app/src/main/res/mipmap-mdpi/ic_launcher.png", "under 64 pixels comes last")
    }

    func testAppIconsComeBeforeASitesAndTheIDEsIconBeforeAll() throws {
        try png("public/apple-touch-icon.png", 180)
        try png("ios/Runner/Assets.xcassets/AppIcon.appiconset/Icon-App-1024x1024@1x.png", 1024)
        XCTAssertEqual(found.first, "ios/Runner/Assets.xcassets/AppIcon.appiconset/Icon-App-1024x1024@1x.png")
        try write(".idea/icon.svg", "<svg xmlns=\"http://www.w3.org/2000/svg\"/>")
        XCTAssertEqual(found.first, ".idea/icon.svg")
    }

    func testIconsTheProjectsFilesName() throws {
        try png("assets/images/app-icon.png", 1024)
        try write("app.json", #"{"expo": {"name": "Weather", "icon": "./assets/images/app-icon.png"}}"#)
        XCTAssertEqual(found, ["assets/images/app-icon.png"])

        try FileManager.default.removeItem(at: root.appendingPathComponent("app.json"))
        try write("Weather/Assets/weather.ico", Data([0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 1, 0, 32, 0, 0, 0, 0, 0, 22, 0, 0, 0]))
        try write("Weather/Weather.csproj", "<Project><PropertyGroup><ApplicationIcon>Assets\\weather.ico</ApplicationIcon></PropertyGroup></Project>")
        XCTAssertEqual(found.first, "Weather/Assets/weather.ico")

        try write("game/project.godot", "[application]\nconfig/icon=\"res://art/icon.svg\"\n")
        try write("game/art/icon.svg", "<svg xmlns=\"http://www.w3.org/2000/svg\"/>")
        try write("manifest.json", #"{"manifest_version": 3, "icons": {"16": "icons/i16.png", "128": "icons/i128.png"}}"#)
        try png("icons/i16.png", 16)
        try png("icons/i128.png", 128)
        // Equally good: in the order the files that name them are read.
        XCTAssertEqual(Array(found.prefix(3)), ["icons/i128.png", "game/art/icon.svg", "Weather/Assets/weather.ico"])
    }

    /// A solution with its projects in src/ (#183): the one that names an icon, not the library or the tests beside it.
    func testADotNetSolutionWithItsProjectsInSrc() throws {
        try write("Weather.sln", "")
        try write("src/Weather.Core/Weather.Core.csproj", "<Project><PropertyGroup /></Project>")
        try write("src/Weather/Weather.csproj", "<Project><PropertyGroup><ApplicationIcon>Resources\\sun.ico</ApplicationIcon></PropertyGroup></Project>")
        try write("src/Weather/Resources/sun.ico", Data([0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 1, 0, 32, 0, 0, 0, 0, 0, 22, 0, 0, 0]))
        XCTAssertEqual(found, ["src/Weather/Resources/sun.ico"])
    }

    func testASitesIconAsItsPageLinksIt() throws {
        try write("index.html", #"<html><head><link rel="icon" type="image/svg+xml" href="/brand.svg?v=2"><link rel="stylesheet" href="/x.css"></head></html>"#)
        try write("public/brand.svg", "<svg xmlns=\"http://www.w3.org/2000/svg\"/>")
        try write("public/favicon.ico", Data([0, 0, 1, 0, 1, 0, 32, 32, 0, 0, 1, 0, 32, 0, 0, 0, 0, 0, 22, 0, 0, 0]))
        XCTAssertEqual(found, ["public/brand.svg", "public/favicon.ico"])
    }

    func testWhatCannotBeAProjectsIconIsPassedOver() throws {
        try png("docs/logo.png", 1200, 300) // a README banner
        try write("public/favicon.ico", Data()) // Laravel's empty one
        try png("node_modules/pkg/src/main/res/mipmap-xxhdpi/ic_launcher.png", 144) // someone else's
        try png("assets/icon.png", 8) // too small to be one
        try write("icon.png", "not a picture")
        XCTAssertEqual(found, [])
        XCTAssertNil(ProjectIcon.thumbnail(in: root))
    }

    func testTheIconIsKeptSmallWhateverItsSize() throws {
        let context = CGContext(data: nil, width: 1024, height: 1024, bitsPerComponent: 8, bytesPerRow: 0,
                                space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
        context.setFillColor(CGColor(srgbRed: 0.2, green: 0.6, blue: 0.3, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: 1024, height: 1024))
        let data = NSBitmapImageRep(cgImage: context.makeImage()!).representation(using: .png, properties: [:])!
        try write("Weather/Assets.xcassets/AppIcon.appiconset/AppIcon.png", data)
        let image = try XCTUnwrap(ProjectIcon.thumbnail(in: root))
        XCTAssertEqual(max(image.width, image.height), 96)

        try write(".idea/icon.svg", #"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="10" height="10" fill="red"/></svg>"#)
        let vector = try XCTUnwrap(ProjectIcon.thumbnail(in: root))
        XCTAssertEqual(max(vector.width, vector.height), 96)
    }
}
