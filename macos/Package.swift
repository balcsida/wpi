// swift-tools-version:6.0
// The macOS app of wpi: a SwiftUI window over the program `wpi-backend`.
//
// `WPICore` holds everything that is not drawing: the types of the protocol,
// the process of the backend, and what each view shows. It uses Foundation
// only, so that it builds and is tested on Linux too. `WPInternals` is the
// app; it exists only on macOS.

import PackageDescription

var products: [Product] = [
    .library(name: "WPICore", targets: ["WPICore"]),
]

var targets: [Target] = [
    .target(name: "WPICore"),
    .testTarget(name: "WPICoreTests", dependencies: ["WPICore"]),
]

#if os(macOS)
products.append(.executable(name: "WPInternals", targets: ["WPInternals"]))
targets.append(
    .executableTarget(
        name: "WPInternals",
        dependencies: ["WPICore"],
        // The app was written without a Mac to compile it on. The language
        // mode 5 turns mistakes in actor isolation into warnings instead of
        // errors; WPICore, which is compiled and tested, uses mode 6.
        swiftSettings: [.swiftLanguageMode(.v5)]
    )
)
#endif

let package = Package(
    name: "WPInternals",
    platforms: [.macOS(.v14)],
    products: products,
    targets: targets
)
